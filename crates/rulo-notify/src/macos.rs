use crate::sound::play_sound_configured;
use crate::{
    NotifyCallbackEvent, PlanStore, category_signature, prune_categories, resolve_plan_callback,
};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};
use objc2_foundation::{
    NSArray, NSBundle, NSData, NSDictionary, NSError, NSObject, NSObjectProtocol, NSSet, NSString,
};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationAction, UNNotificationActionOptions, UNNotificationCategory,
    UNNotificationCategoryOptions, UNNotificationContent, UNNotificationDefaultActionIdentifier,
    UNNotificationDismissActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings,
    UNTextInputNotificationAction, UNTextInputNotificationResponse, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use parking_lot::Mutex;
use rulo_agents::{AgentKind, AgentNotificationEvent, NotificationTransition, PromptPlan};
use std::collections::HashMap;
use std::ffi::CStr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::ptr::{NonNull, null, null_mut};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

#[link(name = "Intents", kind = "framework")]
unsafe extern "C" {}

const REPLY_ACTION_ID: &str = "rulo.reply";
const MAX_TRACKED_PLANS: usize = 64;
const MAX_CATEGORIES: usize = 48;
const AUTH_UNKNOWN: u8 = 0;
const AUTH_DENIED: u8 = 1;
const AUTH_AUTHORIZED: u8 = 2;

struct SharedNotifyState {
    plans_by_request: Mutex<PlanStore<PromptPlan>>,
    delivered_ids_by_pane: Mutex<HashMap<String, Vec<String>>>,
    callback: Mutex<Option<Arc<dyn Fn(NotifyCallbackEvent) + Send + Sync>>>,
    notification_seq: AtomicU64,
    auth_state: AtomicU8,
}

fn shared_state() -> &'static SharedNotifyState {
    static STATE: OnceLock<SharedNotifyState> = OnceLock::new();
    STATE.get_or_init(|| SharedNotifyState {
        plans_by_request: Mutex::new(PlanStore::new(MAX_TRACKED_PLANS)),
        delivered_ids_by_pane: Mutex::new(HashMap::new()),
        callback: Mutex::new(None),
        notification_seq: AtomicU64::new(1),
        auth_state: AtomicU8::new(AUTH_UNKNOWN),
    })
}

/// Opens macOS System Settings directly to the Notifications pane.
pub fn open_notification_settings() -> bool {
    Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RuloNotificationDelegate"]
    #[ivars = ()]
    struct RuloNotificationDelegate;

    unsafe impl NSObjectProtocol for RuloNotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for RuloNotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present_notification(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion_handler: &block2::Block<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            // Always show banner + notification center entry even when RULO is frontmost
            // (focus-aware suppression already filters out the currently-viewed pane before delivery).
            let opts =
                UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List;
            completion_handler.call((opts,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive_response(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            completion_handler: &block2::Block<dyn Fn()>,
        ) {
            handle_notification_response(response);
            completion_handler.call(());
        }
    }
);

impl RuloNotificationDelegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

fn extract_pane_id_from_response(response: &UNNotificationResponse) -> String {
    let request = response.notification().request();
    let user_info = request.content().userInfo();
    let key = NSString::from_str("pane_id");
    let val: Option<Retained<AnyObject>> = unsafe { msg_send![&*user_info, objectForKey: &*key] };
    if let Some(obj) = val {
        if let Ok(ns_str) = obj.downcast::<NSString>() {
            let s = ns_str.to_string();
            if !s.is_empty() {
                return s;
            }
        }
    }
    let request_id = request.identifier().to_string();
    let stripped = request_id.strip_prefix("rulo:").unwrap_or(&request_id);
    stripped.split(':').next().unwrap_or(stripped).to_string()
}

fn remove_delivered_id(pane_id: &str, request_id: &str) {
    let mut map = shared_state().delivered_ids_by_pane.lock();
    if let Some(ids) = map.get_mut(pane_id) {
        ids.retain(|id| id != request_id);
        if ids.is_empty() {
            map.remove(pane_id);
        }
    }
}

fn handle_notification_response(response: &UNNotificationResponse) {
    let action_id = response.actionIdentifier().to_string();
    let pane_id = extract_pane_id_from_response(response);

    let request_id = response.notification().request().identifier().to_string();
    remove_delivered_id(&pane_id, &request_id);

    let dismiss_id = unsafe { UNNotificationDismissActionIdentifier.to_string() };
    if action_id == dismiss_id {
        shared_state().plans_by_request.lock().remove(&request_id);
        return;
    }

    let default_id = unsafe { UNNotificationDefaultActionIdentifier.to_string() };
    let cb = shared_state().callback.lock().clone();
    let Some(cb) = cb else {
        return;
    };

    if action_id == default_id {
        shared_state().plans_by_request.lock().remove(&request_id);
        cb(NotifyCallbackEvent::FocusPane { pane_id });
        return;
    }

    // Each banner resolves against its own plan (keyed by request id), never the pane's newest one.
    // The entry is consumed: a pane dismissed/superseded since delivery has no entry and is ignored.
    let plan = {
        let mut store = shared_state().plans_by_request.lock();
        let entry = store.get(&request_id);
        store.remove(&request_id);
        entry.map(|e| e.plan)
    };

    let reply_text = if action_id == REPLY_ACTION_ID {
        response
            .downcast_ref::<UNTextInputNotificationResponse>()
            .map(|text_resp| text_resp.userText().to_string())
    } else {
        None
    };

    if let Some(ev) = resolve_plan_callback(pane_id, &action_id, REPLY_ACTION_ID, reply_text, plan)
    {
        cb(ev);
    }
}

pub struct RuloNotifier {
    bundled: bool,
    _delegate: Option<Retained<RuloNotificationDelegate>>,
    categories: Mutex<CategoryRegistry>,
}

#[derive(Default)]
struct CategoryRegistry {
    order: Vec<String>,
    by_id: HashMap<String, Retained<UNNotificationCategory>>,
}

impl RuloNotifier {
    pub fn init(callback: Arc<dyn Fn(NotifyCallbackEvent) + Send + Sync>) -> Self {
        *shared_state().callback.lock() = Some(callback);

        let bundled = NSBundle::mainBundle().bundleIdentifier().is_some();
        if !bundled {
            tracing::info!(
                "RULO launched outside .app bundle — native UNUserNotificationCenter inactive (build with scripts/bundle-macos.sh for full banners)"
            );
            return Self {
                bundled: false,
                _delegate: None,
                categories: Mutex::new(CategoryRegistry::default()),
            };
        }

        let center = UNUserNotificationCenter::currentNotificationCenter();
        let delegate = RuloNotificationDelegate::new();
        let proto = ProtocolObject::from_ref(&*delegate);
        center.setDelegate(Some(proto));

        let opts = UNAuthorizationOptions::Alert
            | UNAuthorizationOptions::Sound
            | UNAuthorizationOptions::Badge;
        let auth_block = RcBlock::new(|granted: objc2::runtime::Bool, err: *mut NSError| {
            if !err.is_null() {
                let err_ref = unsafe { &*err };
                tracing::warn!("UNUserNotificationCenter auth error: {:?}", err_ref);
            } else {
                tracing::info!(
                    "UNUserNotificationCenter authorization granted={}",
                    granted.as_bool()
                );
            }
            shared_state().auth_state.store(
                if granted.as_bool() {
                    AUTH_AUTHORIZED
                } else {
                    AUTH_DENIED
                },
                Ordering::Relaxed,
            );
        });
        center.requestAuthorizationWithOptions_completionHandler(opts, &auth_block);

        Self {
            bundled: true,
            _delegate: Some(delegate),
            categories: Mutex::new(CategoryRegistry::default()),
        }
    }

    pub fn refresh_authorization_status(&self) {
        if !self.bundled {
            return;
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let settings_block = RcBlock::new(|settings: NonNull<UNNotificationSettings>| {
            let status = unsafe { settings.as_ref().authorizationStatus() };
            let mapped = if status == UNAuthorizationStatus::Denied {
                AUTH_DENIED
            } else if status == UNAuthorizationStatus::Authorized
                || status == UNAuthorizationStatus::Provisional
            {
                AUTH_AUTHORIZED
            } else {
                AUTH_UNKNOWN
            };
            shared_state().auth_state.store(mapped, Ordering::Relaxed);
        });
        center.getNotificationSettingsWithCompletionHandler(&settings_block);
    }

    pub fn is_permission_denied(&self) -> bool {
        self.bundled && shared_state().auth_state.load(Ordering::Relaxed) == AUTH_DENIED
    }

    pub fn is_bundled(&self) -> bool {
        self.bundled
    }

    pub fn deliver(&self, event: &AgentNotificationEvent, play_sound: bool, sound_volume: f32) {
        self.deliver_with_sound_opts(event, play_sound, sound_volume, 1, None);
    }

    pub fn deliver_with_sound_opts(
        &self,
        event: &AgentNotificationEvent,
        play_sound: bool,
        sound_volume: f32,
        sound_repeat: u8,
        custom_sound: Option<&str>,
    ) {
        if play_sound {
            play_sound_configured(
                event.agent,
                event.transition,
                sound_volume,
                sound_repeat,
                custom_sound,
            );
        }

        if matches!(
            event.transition,
            NotificationTransition::Blocked
                | NotificationTransition::Failed
                | NotificationTransition::RateLimited
        ) {
            self.request_dock_attention();
        }

        if !self.bundled {
            tracing::info!(
                "notification [unbundled] agent={} pane={} title={:?} subtitle={:?} body={:?}",
                event.agent.id(),
                event.pane_id,
                event.title,
                event.subtitle,
                event.body
            );
            return;
        }

        let seq = shared_state()
            .notification_seq
            .fetch_add(1, Ordering::Relaxed);
        let req_id_str = format!("rulo:{}:{seq}", event.pane_id);

        let center = UNUserNotificationCenter::currentNotificationCenter();
        let category_id = self.register_category_for_plan(&center, &event.plan);
        shared_state().plans_by_request.lock().insert(
            &req_id_str,
            &event.pane_id,
            category_id.clone(),
            event.plan.clone(),
        );

        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&event.title));
        content.setSubtitle(&NSString::from_str(&event.subtitle));
        content.setBody(&NSString::from_str(&event.body));
        content.setThreadIdentifier(&NSString::from_str(&format!("rulo:{}", event.agent.id())));
        if let Some(cat_id) = category_id {
            content.setCategoryIdentifier(&NSString::from_str(&cat_id));
        }

        // Attach pane_id in userInfo so clicks/replies always target the right pane
        let key = NSString::from_str("pane_id");
        let val = NSString::from_str(&event.pane_id);
        let keys = [&*key];
        let vals: [&AnyObject; 1] = [val.as_ref()];
        let user_info = NSDictionary::from_slices(&keys, &vals);
        let untyped: Retained<NSDictionary> = unsafe { Retained::cast_unchecked(user_info) };
        unsafe { content.setUserInfo(&untyped) };

        // Upgrade to a macOS Communication Notification (INSendMessageIntent) so the
        // agent's official logo (Antigravity, Claude, Codex, OpenCode, Gemini) renders
        // as the primary avatar on the left with RULO's mini-badge, grouped per agent!
        let final_content: Retained<UNNotificationContent> =
            apply_agent_communication_intent(&content, event)
                .unwrap_or_else(|| Retained::into_super(content));

        // Unique per-notification ID so multiple alerts stack & group cleanly by agent.
        // Evict overflow IDs from Notification Center as well so they never linger orphaned.
        let evicted: Vec<String> = {
            let mut map = shared_state().delivered_ids_by_pane.lock();
            let entry = map.entry(event.pane_id.clone()).or_default();
            entry.push(req_id_str.clone());
            if entry.len() > 16 {
                let overflow = entry.len() - 16;
                entry.drain(0..overflow).collect()
            } else {
                Vec::new()
            }
        };
        if !evicted.is_empty() {
            let ns_ids: Vec<Retained<NSString>> =
                evicted.iter().map(|s| NSString::from_str(s)).collect();
            let refs: Vec<&NSString> = ns_ids.iter().map(|s| &**s).collect();
            let ids = NSArray::from_slice(&refs);
            center.removeDeliveredNotificationsWithIdentifiers(&ids);
        }

        let req_id = NSString::from_str(&req_id_str);
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &req_id,
            &final_content,
            None,
        );

        let add_block = RcBlock::new(|err: *mut NSError| {
            if !err.is_null() {
                let err_ref = unsafe { &*err };
                tracing::warn!("failed to deliver native notification: {:?}", err_ref);
            }
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&add_block));
    }

    fn register_category_for_plan(
        &self,
        center: &UNUserNotificationCenter,
        plan: &PromptPlan,
    ) -> Option<String> {
        if plan.actions.is_empty() && plan.reply_placeholder.is_none() {
            return None;
        }

        let shown: Vec<(&str, &str)> = plan
            .actions
            .iter()
            .take(4)
            .map(|a| (a.id.as_str(), a.label.as_str()))
            .collect();
        let cat_id = category_signature(&shown, plan.reply_placeholder.as_deref());
        // One category per identical action signature: banners already on screen keep their buttons.
        if self.categories.lock().by_id.contains_key(&cat_id) {
            return Some(cat_id);
        }

        let mut ns_actions: Vec<Retained<UNNotificationAction>> = Vec::new();
        for action in plan.actions.iter().take(4) {
            let act = UNNotificationAction::actionWithIdentifier_title_options(
                &NSString::from_str(&action.id),
                &NSString::from_str(&action.label),
                UNNotificationActionOptions::empty(),
            );
            ns_actions.push(act);
        }

        if let Some(ref placeholder) = plan.reply_placeholder {
            let reply_act = UNTextInputNotificationAction::actionWithIdentifier_title_options_textInputButtonTitle_textInputPlaceholder(
                &NSString::from_str(REPLY_ACTION_ID),
                &NSString::from_str("Reply"),
                UNNotificationActionOptions::empty(),
                &NSString::from_str("Send"),
                &NSString::from_str(placeholder),
            );
            // Upcast UNTextInputNotificationAction -> UNNotificationAction
            let base: Retained<UNNotificationAction> = Retained::into_super(reply_act);
            ns_actions.push(base);
        }

        let action_refs: Vec<&UNNotificationAction> = ns_actions.iter().map(|a| &**a).collect();
        let actions_array = NSArray::from_slice(&action_refs);
        let empty_intents: Retained<NSArray<NSString>> = NSArray::new();

        let category =
            UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
                &NSString::from_str(&cat_id),
                &actions_array,
                &empty_intents,
                UNNotificationCategoryOptions::CustomDismissAction,
            );

        let in_use = shared_state().plans_by_request.lock().category_ids();
        let mut cats = self.categories.lock();
        cats.order.push(cat_id.clone());
        cats.by_id.insert(cat_id.clone(), category);
        for gone in prune_categories(&mut cats.order, &in_use, &cat_id, MAX_CATEGORIES) {
            cats.by_id.remove(&gone);
        }
        let cat_refs: Vec<&UNNotificationCategory> = cats.by_id.values().map(|c| &**c).collect();
        let cat_set = NSSet::from_slice(&cat_refs);
        center.setNotificationCategories(&cat_set);

        Some(cat_id)
    }

    pub fn dismiss_pane(&self, pane_id: &str) {
        shared_state().plans_by_request.lock().remove_pane(pane_id);
        let mut tracked = shared_state()
            .delivered_ids_by_pane
            .lock()
            .remove(pane_id)
            .unwrap_or_default();
        if !self.bundled {
            return;
        }
        if tracked.is_empty() {
            return;
        }
        tracked.push(format!("rulo:{pane_id}"));
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let ns_ids: Vec<Retained<NSString>> =
            tracked.iter().map(|s| NSString::from_str(s)).collect();
        let refs: Vec<&NSString> = ns_ids.iter().map(|s| &**s).collect();
        let ids = NSArray::from_slice(&refs);
        center.removeDeliveredNotificationsWithIdentifiers(&ids);
    }

    pub fn update_dock_badge(&self, waiting_count: usize) {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            let tile = app.dockTile();
            if waiting_count > 0 {
                let label = NSString::from_str(&waiting_count.to_string());
                tile.setBadgeLabel(Some(&label));
            } else {
                tile.setBadgeLabel(None);
            }
        }
    }

    pub fn request_dock_attention(&self) {
        if let Some(mtm) = MainThreadMarker::new() {
            let app = NSApplication::sharedApplication(mtm);
            if !app.isActive() {
                app.requestUserAttention(NSRequestUserAttentionType::InformationalRequest);
            }
        }
    }
}

fn agent_icon_png_path(agent: AgentKind) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let contents = exe.parent()?.parent()?;
    let path = contents
        .join("Resources")
        .join("AgentIcons")
        .join(format!("{}.png", agent.id()));
    if path.is_file() { Some(path) } else { None }
}

fn agent_icon_png_bytes(agent: AgentKind) -> Option<Arc<[u8]>> {
    static CACHE: OnceLock<Mutex<HashMap<AgentKind, Option<Arc<[u8]>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().get(&agent) {
        return hit.clone();
    }
    let loaded = agent_icon_png_path(agent)
        .and_then(|p| std::fs::read(&p).ok())
        .filter(|b| !b.is_empty())
        .map(Arc::<[u8]>::from);
    cache.lock().insert(agent, loaded.clone());
    loaded
}

fn apply_agent_communication_intent(
    content: &UNMutableNotificationContent,
    event: &AgentNotificationEvent,
) -> Option<Retained<UNNotificationContent>> {
    let png_bytes = agent_icon_png_bytes(event.agent)?;

    let handle_cls = AnyClass::get(CStr::from_bytes_with_nul(b"INPersonHandle\0").ok()?)?;
    let image_cls = AnyClass::get(CStr::from_bytes_with_nul(b"INImage\0").ok()?)?;
    let person_cls = AnyClass::get(CStr::from_bytes_with_nul(b"INPerson\0").ok()?)?;
    let intent_cls = AnyClass::get(CStr::from_bytes_with_nul(b"INSendMessageIntent\0").ok()?)?;
    let interaction_cls = AnyClass::get(CStr::from_bytes_with_nul(b"INInteraction\0").ok()?)?;

    let agent_key = format!("rulo:{}", event.agent.id());
    let handle_val = NSString::from_str(&agent_key);
    let display_name = NSString::from_str(event.agent.display_name());
    let custom_id = NSString::from_str(&agent_key);
    let body_ns = NSString::from_str(&event.body);
    let conv_id = NSString::from_str(&agent_key);
    let service_name = NSString::from_str("RULO");
    let png_data = NSData::with_bytes(&png_bytes);

    unsafe {
        let handle_alloc: *mut AnyObject = msg_send![handle_cls, alloc];
        let handle_ptr: *mut AnyObject =
            msg_send![handle_alloc, initWithValue: &*handle_val, type: 0isize];
        let handle = Retained::from_raw(handle_ptr)?;

        let image: Option<Retained<AnyObject>> =
            msg_send![image_cls, imageWithImageData: &*png_data];
        let image = image?;

        let person_alloc: *mut AnyObject = msg_send![person_cls, alloc];
        let sender_ptr: *mut AnyObject = msg_send![
            person_alloc,
            initWithPersonHandle: &*handle,
            nameComponents: null::<AnyObject>(),
            displayName: &*display_name,
            image: &*image,
            contactIdentifier: null::<AnyObject>(),
            customIdentifier: &*custom_id,
            isMe: Bool::NO,
            suggestionType: 0isize
        ];
        let sender = Retained::from_raw(sender_ptr)?;

        let intent_alloc: *mut AnyObject = msg_send![intent_cls, alloc];
        let intent_ptr: *mut AnyObject = msg_send![
            intent_alloc,
            initWithRecipients: null::<AnyObject>(),
            outgoingMessageType: 0isize,
            content: &*body_ns,
            speakableGroupName: null::<AnyObject>(),
            conversationIdentifier: &*conv_id,
            serviceName: &*service_name,
            sender: &*sender,
            attachments: null::<AnyObject>()
        ];
        let intent = Retained::from_raw(intent_ptr)?;

        let inter_alloc: *mut AnyObject = msg_send![interaction_cls, alloc];
        let inter_ptr: *mut AnyObject = msg_send![
            inter_alloc,
            initWithIntent: &*intent,
            response: null::<AnyObject>()
        ];
        if let Some(interaction) = Retained::from_raw(inter_ptr) {
            // INInteractionDirectionIncoming = 2
            let _: () = msg_send![&*interaction, setDirection: 2isize];
            let _: () =
                msg_send![&*interaction, donateInteractionWithCompletion: null::<AnyObject>()];
        }

        let mut err: *mut NSError = null_mut();
        let updated: Option<Retained<UNNotificationContent>> = msg_send![
            content,
            contentByUpdatingWithProvider: &*intent,
            error: &mut err
        ];
        if !err.is_null() {
            let err_ref = &*err;
            tracing::warn!(
                "Communication Notification intent update failed (falling back to standard): {:?}",
                err_ref
            );
            return None;
        }
        updated
    }
}
