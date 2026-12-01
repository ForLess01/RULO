use crate::sound::play_sound_async;
use crate::NotifyCallbackEvent;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};
use objc2_foundation::{
    NSArray, NSBundle, NSDictionary, NSError, NSObject, NSObjectProtocol, NSSet, NSString,
};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationAction,
    UNNotificationActionOptions, UNNotificationCategory, UNNotificationCategoryOptions,
    UNNotificationDefaultActionIdentifier, UNNotificationDismissActionIdentifier,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNTextInputNotificationAction, UNTextInputNotificationResponse, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use parking_lot::Mutex;
use ret_agents::{AgentNotificationEvent, NotificationTransition, PromptPlan};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

const REPLY_ACTION_ID: &str = "ret.reply";

struct SharedNotifyState {
    plans_by_pane: Mutex<HashMap<String, PromptPlan>>,
    callback: Mutex<Option<Arc<dyn Fn(NotifyCallbackEvent) + Send + Sync>>>,
    category_seq: AtomicU64,
}

fn shared_state() -> &'static SharedNotifyState {
    static STATE: OnceLock<SharedNotifyState> = OnceLock::new();
    STATE.get_or_init(|| SharedNotifyState {
        plans_by_pane: Mutex::new(HashMap::new()),
        callback: Mutex::new(None),
        category_seq: AtomicU64::new(1),
    })
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RetNotificationDelegate"]
    #[ivars = ()]
    struct RetNotificationDelegate;

    unsafe impl NSObjectProtocol for RetNotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for RetNotificationDelegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present_notification(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion_handler: &block2::Block<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            // Always show banner + notification center entry even when ReT is frontmost
            // (focus-aware suppression already filters out the currently-viewed pane before delivery).
            let opts = UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List;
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

impl RetNotificationDelegate {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

fn handle_notification_response(response: &UNNotificationResponse) {
    let action_id = response.actionIdentifier().to_string();
    let request_id = response.notification().request().identifier().to_string();
    let pane_id = request_id
        .strip_prefix("ret:")
        .unwrap_or(&request_id)
        .to_string();

    let dismiss_id = unsafe { UNNotificationDismissActionIdentifier.to_string() };
    if action_id == dismiss_id {
        return;
    }

    let default_id = unsafe { UNNotificationDefaultActionIdentifier.to_string() };
    let cb = shared_state().callback.lock().clone();
    let Some(cb) = cb else {
        return;
    };

    if action_id == default_id {
        cb(NotifyCallbackEvent::FocusPane { pane_id });
        return;
    }

    let plan = shared_state().plans_by_pane.lock().get(&pane_id).cloned();

    if action_id == REPLY_ACTION_ID {
        if let Some(text_resp) = response.downcast_ref::<UNTextInputNotificationResponse>() {
            let reply_text = text_resp.userText().to_string();
            let (prefix_keys, is_blocked) = match &plan {
                Some(p) => (p.reply_prefix_keys.clone(), p.kind.is_blocked_kind()),
                None => (Vec::new(), false),
            };
            if !reply_text.trim().is_empty() {
                cb(NotifyCallbackEvent::QuickReply {
                    pane_id,
                    text: reply_text,
                    prefix_keys,
                    is_blocked_plan: is_blocked,
                });
            }
        }
        return;
    }

    if let Some(plan) = plan {
        if let Some(action) = plan.actions.into_iter().find(|a| a.id == action_id) {
            cb(NotifyCallbackEvent::ExecuteAction {
                pane_id,
                action,
                is_blocked_plan: plan.kind.is_blocked_kind(),
            });
        }
    }
}

pub struct RetNotifier {
    bundled: bool,
    _delegate: Option<Retained<RetNotificationDelegate>>,
    categories: Mutex<Vec<Retained<UNNotificationCategory>>>,
}

impl RetNotifier {
    pub fn init(callback: Arc<dyn Fn(NotifyCallbackEvent) + Send + Sync>) -> Self {
        *shared_state().callback.lock() = Some(callback);

        let bundled = NSBundle::mainBundle().bundleIdentifier().is_some();
        if !bundled {
            tracing::info!(
                "ReT launched outside .app bundle — native UNUserNotificationCenter inactive (build with scripts/bundle-macos.sh for full banners)"
            );
            return Self {
                bundled: false,
                _delegate: None,
                categories: Mutex::new(Vec::new()),
            };
        }

        let center = UNUserNotificationCenter::currentNotificationCenter();
        let delegate = RetNotificationDelegate::new();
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
                tracing::info!("UNUserNotificationCenter authorization granted={}", granted.as_bool());
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(opts, &auth_block);

        Self {
            bundled: true,
            _delegate: Some(delegate),
            categories: Mutex::new(Vec::new()),
        }
    }

    pub fn is_bundled(&self) -> bool {
        self.bundled
    }

    pub fn deliver(&self, event: &AgentNotificationEvent, play_sound: bool, sound_volume: f32) {
        if play_sound {
            play_sound_async(event.agent, event.transition, sound_volume);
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

        shared_state()
            .plans_by_pane
            .lock()
            .insert(event.pane_id.clone(), event.plan.clone());

        let center = UNUserNotificationCenter::currentNotificationCenter();
        let category_id = self.register_category_for_plan(&center, &event.pane_id, &event.plan);

        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&event.title));
        content.setSubtitle(&NSString::from_str(&event.subtitle));
        content.setBody(&NSString::from_str(&event.body));
        content.setThreadIdentifier(&NSString::from_str(&format!("ret:{}", event.agent.id())));
        if let Some(cat_id) = category_id {
            content.setCategoryIdentifier(&NSString::from_str(&cat_id));
        }

        // Attach pane_id in userInfo for debugging/extensibility
        let key = NSString::from_str("pane_id");
        let val = NSString::from_str(&event.pane_id);
        let keys = [&*key];
        let vals: [&AnyObject; 1] = [val.as_ref()];
        let user_info = NSDictionary::from_slices(&keys, &vals);
        let untyped: Retained<NSDictionary> = unsafe { Retained::cast_unchecked(user_info) };
        unsafe { content.setUserInfo(&untyped) };

        let req_id = NSString::from_str(&format!("ret:{}", event.pane_id));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &req_id,
            &content,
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
        pane_id: &str,
        plan: &PromptPlan,
    ) -> Option<String> {
        if plan.actions.is_empty() && plan.reply_placeholder.is_none() {
            return None;
        }

        let seq = shared_state().category_seq.fetch_add(1, Ordering::Relaxed);
        let cat_id = format!("ret.cat.{pane_id}.{seq}");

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
                &NSString::from_str("Responder"),
                UNNotificationActionOptions::empty(),
                &NSString::from_str("Enviar"),
                &NSString::from_str(placeholder),
            );
            // Upcast UNTextInputNotificationAction -> UNNotificationAction
            let base: Retained<UNNotificationAction> = Retained::into_super(reply_act);
            ns_actions.push(base);
        }

        let action_refs: Vec<&UNNotificationAction> = ns_actions.iter().map(|a| &**a).collect();
        let actions_array = NSArray::from_slice(&action_refs);
        let empty_intents: Retained<NSArray<NSString>> = NSArray::new();

        let category = UNNotificationCategory::categoryWithIdentifier_actions_intentIdentifiers_options(
            &NSString::from_str(&cat_id),
            &actions_array,
            &empty_intents,
            UNNotificationCategoryOptions::CustomDismissAction,
        );

        let mut cats = self.categories.lock();
        cats.push(category);
        if cats.len() > 24 {
            let drain_count = cats.len() - 24;
            cats.drain(0..drain_count);
        }
        let cat_refs: Vec<&UNNotificationCategory> = cats.iter().map(|c| &**c).collect();
        let cat_set = NSSet::from_slice(&cat_refs);
        center.setNotificationCategories(&cat_set);

        Some(cat_id)
    }

    pub fn dismiss_pane(&self, pane_id: &str) {
        shared_state().plans_by_pane.lock().remove(pane_id);
        if !self.bundled {
            return;
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let id = NSString::from_str(&format!("ret:{pane_id}"));
        let ids = NSArray::from_slice(&[&*id]);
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

// Keep unused import lint quiet when NonNull is needed by future extensions
#[allow(dead_code)]
fn _keep_nonnull(_: Option<NonNull<u8>>) {}
