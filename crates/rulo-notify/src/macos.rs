use crate::sound::play_sound_configured;
use crate::{
    NotificationAuthStatus, NotifyCallbackEvent, PlanStore, category_signature, prune_categories,
    resolve_plan_callback,
};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};
use objc2_foundation::{
    NSArray, NSBundle, NSDictionary, NSError, NSObject, NSObjectProtocol, NSSet, NSString, NSURL,
};
use objc2_user_notifications::{
    UNAlertStyle, UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
    UNNotification, UNNotificationAction, UNNotificationActionOptions, UNNotificationAttachment,
    UNNotificationCategory, UNNotificationCategoryOptions, UNNotificationContent,
    UNNotificationDefaultActionIdentifier, UNNotificationDismissActionIdentifier,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSetting, UNNotificationSettings, UNTextInputNotificationAction,
    UNTextInputNotificationResponse, UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use parking_lot::Mutex;
use rulo_agents::{AgentKind, AgentNotificationEvent, NotificationTransition, PromptPlan};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

const REPLY_ACTION_ID: &str = "rulo.reply";
const MAX_TRACKED_PLANS: usize = 64;
const MAX_CATEGORIES: usize = 48;
const AUTH_UNKNOWN: u8 = 0;
const AUTH_UNBUNDLED: u8 = 1;
const AUTH_NOT_DETERMINED: u8 = 2;
const AUTH_AUTHORIZED: u8 = 3;
const AUTH_BANNERS_DISABLED: u8 = 4;
const AUTH_DENIED: u8 = 5;

fn auth_to_u8(status: NotificationAuthStatus) -> u8 {
    match status {
        NotificationAuthStatus::Unknown => AUTH_UNKNOWN,
        NotificationAuthStatus::Unbundled => AUTH_UNBUNDLED,
        NotificationAuthStatus::NotDetermined => AUTH_NOT_DETERMINED,
        NotificationAuthStatus::Authorized => AUTH_AUTHORIZED,
        NotificationAuthStatus::BannersDisabled => AUTH_BANNERS_DISABLED,
        NotificationAuthStatus::Denied => AUTH_DENIED,
    }
}

fn auth_from_u8(raw: u8) -> NotificationAuthStatus {
    match raw {
        AUTH_UNBUNDLED => NotificationAuthStatus::Unbundled,
        AUTH_NOT_DETERMINED => NotificationAuthStatus::NotDetermined,
        AUTH_AUTHORIZED => NotificationAuthStatus::Authorized,
        AUTH_BANNERS_DISABLED => NotificationAuthStatus::BannersDisabled,
        AUTH_DENIED => NotificationAuthStatus::Denied,
        _ => NotificationAuthStatus::Unknown,
    }
}

fn classify_un_settings(settings: &UNNotificationSettings) -> NotificationAuthStatus {
    let status = settings.authorizationStatus();
    if status == UNAuthorizationStatus::Denied {
        return NotificationAuthStatus::Denied;
    }
    if status == UNAuthorizationStatus::NotDetermined {
        return NotificationAuthStatus::NotDetermined;
    }
    if status == UNAuthorizationStatus::Authorized || status == UNAuthorizationStatus::Provisional {
        if settings.alertSetting() == UNNotificationSetting::Disabled
            || settings.alertStyle() == UNAlertStyle::None
        {
            return NotificationAuthStatus::BannersDisabled;
        }
        return NotificationAuthStatus::Authorized;
    }
    NotificationAuthStatus::Unknown
}

fn store_auth_status(next: NotificationAuthStatus) {
    let encoded = auth_to_u8(next);
    let prev = shared_state().auth_state.swap(encoded, Ordering::Relaxed);
    if prev != encoded {
        if let Some(cb) = shared_state().callback.lock().clone() {
            cb(NotifyCallbackEvent::AuthStatusChanged(next));
        }
    }
}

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
    reply_labels: Mutex<(String, String)>,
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
            shared_state()
                .auth_state
                .store(AUTH_UNBUNDLED, Ordering::Relaxed);
            tracing::info!(
                "RULO launched outside .app bundle — native UNUserNotificationCenter inactive (build with scripts/bundle-macos.sh for full banners)"
            );
            return Self {
                bundled: false,
                _delegate: None,
                categories: Mutex::new(CategoryRegistry::default()),
                reply_labels: Mutex::new(("Reply".to_string(), "Send".to_string())),
            };
        }

        // Register the delegate before `applicationDidFinishLaunching` finishes so cold-launch
        // banner clicks are routed; defer `requestAuthorization` until `request_authorization()`
        // is called once the main window exists and the app is active.
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let delegate = RuloNotificationDelegate::new();
        let proto = ProtocolObject::from_ref(&*delegate);
        center.setDelegate(Some(proto));

        Self {
            bundled: true,
            _delegate: Some(delegate),
            categories: Mutex::new(CategoryRegistry::default()),
            reply_labels: Mutex::new(("Reply".to_string(), "Send".to_string())),
        }
    }

    pub fn set_action_labels(&self, reply: &str, send: &str, _focus: &str) {
        let mut labels = self.reply_labels.lock();
        labels.0.clear();
        labels.0.push_str(reply);
        labels.1.clear();
        labels.1.push_str(send);
    }

    /// Queries macOS notification settings and prompts for authorization only when the status is
    /// still `NotDetermined`, avoiding redundant `UNErrorDomain Code=1` errors on already-denied
    /// apps. Should be called once the main window is created and the app has finished launching.
    pub fn request_authorization(&self) {
        if !self.bundled {
            return;
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let settings_block = RcBlock::new(|settings: NonNull<UNNotificationSettings>| {
            let mapped = classify_un_settings(unsafe { settings.as_ref() });
            store_auth_status(mapped);
            if mapped != NotificationAuthStatus::NotDetermined {
                tracing::info!("UNUserNotificationCenter current status={:?}", mapped);
                return;
            }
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
                if granted.as_bool() {
                    let recheck = RcBlock::new(|settings: NonNull<UNNotificationSettings>| {
                        store_auth_status(classify_un_settings(unsafe { settings.as_ref() }));
                    });
                    UNUserNotificationCenter::currentNotificationCenter()
                        .getNotificationSettingsWithCompletionHandler(&recheck);
                } else {
                    store_auth_status(NotificationAuthStatus::Denied);
                }
            });
            UNUserNotificationCenter::currentNotificationCenter()
                .requestAuthorizationWithOptions_completionHandler(opts, &auth_block);
        });
        center.getNotificationSettingsWithCompletionHandler(&settings_block);
    }

    pub fn refresh_authorization_status(&self) {
        if !self.bundled {
            return;
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let settings_block = RcBlock::new(|settings: NonNull<UNNotificationSettings>| {
            let mapped = classify_un_settings(unsafe { settings.as_ref() });
            store_auth_status(mapped);
        });
        center.getNotificationSettingsWithCompletionHandler(&settings_block);
    }

    pub fn auth_status(&self) -> NotificationAuthStatus {
        if !self.bundled {
            return NotificationAuthStatus::Unbundled;
        }
        auth_from_u8(shared_state().auth_state.load(Ordering::Relaxed))
    }

    pub fn is_permission_denied(&self) -> bool {
        self.auth_status().needs_system_settings()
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

        if !self.bundled || self.auth_status().blocks_banners() {
            tracing::info!(
                "notification [skipped/unbundled] agent={} pane={} title={:?} subtitle={:?} body={:?}",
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

        // Attach the agent's official logo PNG as a native UNNotificationAttachment thumbnail
        // (works on all macOS bundles without restricted Communication Notification entitlements,
        // and never overwrites `content.title` with just the sender name).
        let mut staged_tmp_path: Option<std::path::PathBuf> = None;
        if let Some((attachment, tmp_path)) = create_agent_icon_attachment(event.agent, seq) {
            let atts = NSArray::from_slice(&[&*attachment]);
            content.setAttachments(&atts);
            staged_tmp_path = Some(tmp_path);
        }
        let final_content: Retained<UNNotificationContent> = Retained::into_super(content);

        // Unique per-notification ID so multiple alerts stack & group cleanly by agent.
        // Evict overflow IDs from Notification Center and `plans_by_request` so they never linger.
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
            {
                let mut plans = shared_state().plans_by_request.lock();
                for id in &evicted {
                    plans.remove(id);
                }
            }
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

        let add_block = RcBlock::new(move |err: *mut NSError| {
            if let Some(ref p) = staged_tmp_path {
                let _ = std::fs::remove_file(p);
            }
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
        let (reply_title, send_title) = {
            let labels = self.reply_labels.lock();
            (labels.0.clone(), labels.1.clone())
        };
        let cat_id = category_signature(
            &shown,
            plan.reply_placeholder.as_deref(),
            (&reply_title, &send_title),
        );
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
                &NSString::from_str(&reply_title),
                UNNotificationActionOptions::empty(),
                &NSString::from_str(&send_title),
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
        if cats.by_id.contains_key(&cat_id) {
            return Some(cat_id);
        }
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

fn create_agent_icon_attachment(
    agent: AgentKind,
    seq: u64,
) -> Option<(Retained<UNNotificationAttachment>, std::path::PathBuf)> {
    let png_bytes = agent_icon_png_bytes(agent)?;
    // UNNotificationAttachment moves the source file into Notification Center's managed
    // attachment store, so stage a fresh copy per request in the OS temp directory.
    let tmp_path = std::env::temp_dir().join(format!(
        "rulo-agent-icon-{}-{}-{seq}.png",
        std::process::id(),
        agent.id()
    ));
    if let Err(err) = std::fs::write(&tmp_path, &*png_bytes) {
        tracing::warn!(
            "failed to stage agent icon attachment {:?}: {err}",
            tmp_path
        );
        return None;
    }

    let id = NSString::from_str(&format!("rulo.agent.{}.{seq}", agent.id()));
    let path_str = tmp_path.to_string_lossy();
    let url = NSURL::fileURLWithPath(&NSString::from_str(&path_str));
    match unsafe {
        UNNotificationAttachment::attachmentWithIdentifier_URL_options_error(&id, &url, None)
    } {
        Ok(att) => Some((att, tmp_path)),
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            tracing::warn!(
                "failed to create UNNotificationAttachment for {}: {:?}",
                agent.id(),
                err
            );
            None
        }
    }
}
