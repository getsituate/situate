use tauri::Manager;
mod ai;
pub(crate) use ai::conversations as ai_conversations;
mod ai_builtin_tools;
mod ai_chat_placement;
mod ai_executor;
mod ai_onboarding;
mod ai_plugin_tools;
mod ai_protocol;
mod ai_user_guide;
mod analytics;
mod appearance;
mod auth_callback;
mod change_history;
mod chat_attachments;
mod keyboard_shortcuts;
#[cfg(all(test, not(target_os = "ios")))]
mod legacy_secret_fixture;
mod theme_selection;

mod conversation_projection;
mod device_locale;
#[cfg(any(desktop, target_os = "ios"))]
mod device_secret;
mod diagnostic_incidents;
mod diagnostics;
mod dictation;
#[cfg(target_os = "ios")]
mod display_division;
mod document_original;
mod document_thumbnails;
mod experimental;
mod external_links;
mod file_tool;
mod files;
mod first_day;
mod gmail;
mod layout;
mod lifecycle;
mod localization;
mod model_failure_capture;
mod onboarding;
mod openai_oauth;
mod plugin_actions;
mod plugin_changes;
mod plugin_checks;
mod plugin_development;
mod plugin_disable;
mod plugin_file_queries;
mod plugin_host;
mod plugin_preview;
mod plugin_recovery;
mod plugin_runtime;
mod plugin_scheduling;
mod plugin_source_files;
mod plugin_sources;
mod plugins;
mod provider_platform;
mod recovery;
mod recovery_email;
mod shell_host;
mod sync_account;
mod sync_pilot;
mod updates;
mod web_tools;
#[cfg(any(target_os = "macos", windows))]
mod window_placement;
mod windows;
mod workspace_preparation;
mod workspaces;

#[cfg(feature = "native-smoke")]
#[path = "../tests/support/agent_e2e.rs"]
mod agent_e2e;
#[cfg(ios_shell_device_smoke)]
#[path = "../tests/support/ios_shell_device.rs"]
mod ios_shell_device;
#[cfg(feature = "native-smoke")]
#[path = "../tests/support/native_smoke.rs"]
mod native_smoke;

macro_rules! application_handler {
    ($($extra:path),* $(,)?) => {
        tauri::generate_handler![
            crate::save_text,
            crate::analytics::analytics_preference,
            crate::analytics::analytics_set_preference,
            crate::analytics::analytics_daily_activity,
            crate::updates::updates_snapshot,
            crate::updates::updates_check,
            crate::updates::updates_set_automatic_install,
            crate::updates::updates_quit_ready,
            crate::updates::updates_window_activity,
            crate::updates::updates_restart_presented,
            crate::updates::updates_install,
            crate::updates::updates_prepare_ack,
            crate::updates::updates_preparation_status,
            crate::dictation::dictation_snapshot,
            crate::dictation::dictation_start,
            crate::dictation::dictation_control,
            crate::plugin_recovery::plugin_recovery_mode,
            crate::plugin_recovery::plugin_recovery_state,
            crate::plugin_recovery::plugin_recovery_resume,
            crate::plugins::plugins_source,
            crate::first_day::first_day_load,
            crate::first_day::first_day_update,
            crate::first_day::first_day_start_suggestion,
            crate::first_day::first_day_has_tasks,
            crate::first_day::workspace_context_document,
            crate::first_day::workspace_context_chat_draft,
            crate::onboarding::onboarding_load,
            crate::onboarding::onboarding_preview,
            crate::onboarding::onboarding_prepare_instructions,
            crate::onboarding::onboarding_save,
            crate::onboarding::onboarding_action,
            crate::onboarding::onboarding_development_prepare,
            crate::plugin_development::plugin_development_create,
            crate::ai_executor::plugin_executor,
            crate::plugin_scheduling::plugin_schedules,
            crate::plugin_scheduling::plugin_schedule_history,
            crate::plugin_scheduling::plugin_schedule_run_now,
            crate::ai_executor::plugin_document_chunk,
            crate::ai_executor::plugin_document_open,
            crate::document_thumbnails::document_thumbnail,
            crate::plugin_disable::plugin_disable,
            crate::plugin_changes::plugin_changes_check,
            crate::change_history::change_revision,
            crate::change_history::change_list,
            crate::plugin_host::plugin_process_abort,
            crate::plugin_development::plugin_development_status,
            crate::plugin_runtime::plugin_runtime,
            crate::experimental::gmail_experiment,
            crate::experimental::google_experiment,
            crate::gmail::installation::gmail_install,
            crate::gmail::installation::google_install,
            crate::appearance::appearance_snapshot,
            crate::appearance::appearance_update,
            crate::keyboard_shortcuts::keyboard_shortcuts_snapshot,
            crate::keyboard_shortcuts::keyboard_shortcuts_update,
            crate::keyboard_shortcuts::keyboard_shortcuts_plugins,
            crate::localization::localization_snapshot,
            crate::localization::localization_update,
            crate::files::files_request,
            crate::external_links::open_web_link,
            crate::diagnostics::diagnostics_register,
            crate::diagnostics::diagnostics_emit,
            crate::diagnostics::diagnostics_release,
            crate::diagnostics::diagnostics_open_log_folder,
            crate::diagnostic_incidents::diagnostic_incidents_snapshot,
            crate::diagnostic_incidents::reports::diagnostic_report_preview,
            crate::diagnostic_incidents::reports::diagnostic_report_send,
            crate::diagnostic_incidents::diagnostic_incidents_set_indicator,
            crate::diagnostic_incidents::diagnostic_incidents_mark_seen,
            crate::model_failure_capture::model_failure_snapshot,
            crate::model_failure_capture::model_failure_set,
            crate::layout::layout_load,
            crate::layout::layout_save,
            crate::lifecycle::lifecycle_status,
            crate::recovery::recovery_register,
            crate::recovery::recovery_request,
            crate::recovery::recovery_status,
            crate::recovery::recovery_ack,
            crate::recovery_email::recovery_open_email,
            crate::sync_account::sync_account,
            crate::sync_account::deletion_ipc::sync_account_deletion,
            crate::sync_account::restore_ipc::sync_restore,
            crate::sync_account::pairing_ipc::sync_pairing,
            crate::sync_pilot::sync_pilot_preference,
            crate::sync_account::setup_ipc::workspace_sync_setup,
            crate::sync_account::restart_ipc::workspace_sync_restart,
            crate::sync_account::management_ipc::workspace_sync_management,
            crate::sync_account::chooser_management_ipc::sync_chooser_management,
            crate::sync_account::replacement_ipc::workspace_sync_replacement,
            #[cfg(any(target_vendor = "apple", windows))]
            crate::sync_account::setup::exchange::runtime::workspace_sync_runtime,
            #[cfg(any(target_vendor = "apple", windows))]
            crate::sync_account::reconnect_ipc::workspace_sync_reconnect,
            #[cfg(any(target_vendor = "apple", windows))]
            crate::sync_account::setup::exchange::runtime::conflict::workspace_sync_conflict_offer,
            #[cfg(any(target_vendor = "apple", windows))]
            crate::sync_account::setup::exchange::runtime::conflict::workspace_sync_conflict_compare,
            #[cfg(any(target_vendor = "apple", windows))]
            crate::sync_account::setup::exchange::runtime::conflict::workspace_sync_choose_source,
            crate::workspaces::workspace_snapshot,
            crate::workspace_preparation::workspace_migrating,
            crate::workspaces::workspace_parent,
            crate::workspaces::workspace_preflight,
            crate::workspaces::setup_edit::workspace_setup_details,
            crate::workspaces::setup_edit::workspace_setup_update,
            crate::workspaces::workspace_action,
            crate::ai::connections::ai_status,
            crate::ai::connections::ai_preview_conversation_status,
            crate::ai::connections::ai_connections,
            crate::ai::discovery::ai_refresh_models,
            crate::ai::connections::ai_select_connection,
            crate::ai::connections::ai_rename_connection,
            crate::ai::connections::ai_select_conversation_model,
            crate::ai::connections::ai_select_conversation_thinking,
            crate::ai::connections::ai_forget_connection,
            crate::ai::ai_select_model,
            crate::ai::model::ai_settings_load,
            crate::ai::model::ai_settings_save,
            crate::ai::ai_save,
            crate::ai::ai_remove,
            crate::ai_conversations::ai_conversations_activity,
            crate::ai_conversations::ai_conversation_snapshot,
            crate::ai_conversations::ai_conversation_history,
            crate::ai_conversations::ai_conversation_prefetch,
            crate::ai_conversations::ai_conversation_ancestor,
            crate::ai_conversations::ai_conversation_subscribe,
            crate::ai_conversations::ai_conversation_ack,
            crate::ai_conversations::ai_conversations_abort,
            crate::ai_conversations::ai_conversation_action,
            crate::ai_conversations::ai_conversation_delete,
            crate::ai::ai_conversation_archive,
            crate::ai::ai_read_replies,
            crate::ai::ai_mark_reply_read,
            crate::ai::ai_conversation_title,
            crate::ai_conversations::ai_presentation_take,
            crate::ai_conversations::ai_presentation_ack,
            crate::ai_conversations::ai_model_check,
            crate::ai_conversations::ai_model_check_cancel,
            crate::ai::ai_attachment_put,
            crate::ai::ai_attachment_read,
            crate::chat_attachments::ai_attachment_pick,
            crate::chat_attachments::ai_attachment_drop,
            crate::chat_attachments::ai_attachment_preview,
            crate::ai::ai_conversations,
            crate::ai::ai_conversation_read,
            crate::ai::ai_create_conversation,
            crate::ai::ai_prepare_close,
            crate::ai::ai_cancel_close,
            crate::ai::login::ai_openai_start,
            crate::ai::login::ai_openai_wait,
            crate::ai::login::ai_openai_cancel,
            $($extra),*
        ]
    };
}
#[cfg(feature = "native-smoke")]
pub(crate) use application_handler;

#[tauri::command]
fn save_text(app: tauri::AppHandle, text: String) -> Result<(), String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|_| "native.storage.appDataUnavailable".to_owned())?;
    situate_core::save_text(&directory, &text).map_err(|_| "native.storage.saveFailed".to_owned())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let recovery_mode = plugin_recovery::PluginRecoveryMode::capture();
    #[cfg(feature = "native-smoke")]
    if !agent_e2e::initialize() {
        return;
    }
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = if option_env!("SITUATE_DISTRIBUTION") == Some("direct") {
        builder
            .menu(lifecycle::application_menu)
            .on_menu_event(|app, event| {
                if event.id() == "situate-quit" {
                    app.exit(0);
                }
            })
    } else {
        builder
    };
    #[cfg(target_os = "ios")]
    let builder = builder.plugin(display_division::init());
    #[cfg(any(target_os = "macos", windows))]
    let builder = builder.manage(window_placement::LastFocused::default());
    #[cfg(any(target_vendor = "apple", windows))]
    let builder = builder
        .manage(sync_account::setup::product::Sessions::default())
        .manage(sync_account::management_ipc::Sessions::default())
        .manage(sync_account::replacement_ipc::Sessions::default())
        .manage(sync_account::setup::exchange::runtime::Sessions::default())
        .manage(sync_account::pairing_ipc::Sessions::default())
        .manage(sync_account::reconnect_ipc::Sessions::default());
    let builder = builder
        .manage(recovery_mode)
        .manage(keyboard_shortcuts::ShortcutPlugins::default())
        .manage(experimental::Preferences::default())
        .manage(gmail::Attempts::default())
        .manage(recovery::Recovery::default())
        .manage(workspace_preparation::Migrations::default())
        .manage(plugin_changes::Changes::default())
        .manage(plugin_actions::Actions::default())
        .manage(plugin_disable::Disables::default())
        .manage(plugin_host::Hosts::default())
        .manage(plugin_preview::Renderers::default())
        .manage(ai::Ai::default())
        .manage(ai_conversations::Conversations::default())
        .manage(ai_executor::Executors::default())
        .manage(plugin_scheduling::Scheduling::default())
        .manage(document_thumbnails::Thumbnails::default())
        .manage(dictation::Dictation::default())
        .manage(diagnostics::Diagnostics::default())
        .manage(diagnostic_incidents::DiagnosticIncidents::default())
        .manage(model_failure_capture::ModelFailureCapture::default())
        .plugin(tauri_plugin_workspace_access::init())
        .plugin(tauri_plugin_provider_platform::init())
        .plugin(tauri_plugin_executor_platform::init())
        .on_window_event(|window, event| {
            // Notify the closing window before saving its placement on this thread.
            #[cfg(any(target_os = "macos", windows))]
            if let tauri::WindowEvent::Focused(focused) = event {
                updates::focus_changed(window, *focused);
            }
            #[cfg(target_os = "ios")]
            if matches!(event, tauri::WindowEvent::Resumed) {
                sync_account::setup::exchange::runtime::reset_streams(window.app_handle());
            }
            workspaces::window_event(window, event);
            #[cfg(any(target_os = "macos", windows))]
            window_placement::window_event(window, event);
            if matches!(event, tauri::WindowEvent::Destroyed) {
                #[cfg(any(target_vendor = "apple", windows))]
                window
                    .app_handle()
                    .state::<sync_account::pairing_ipc::Sessions>()
                    .close(window.label());
                updates::window_changed(window.app_handle(), window.label());
                recovery::window_changed(window.app_handle(), window.label());
                window
                    .app_handle()
                    .state::<ai_conversations::Conversations>()
                    .detach_window(window.label());
                plugin_preview::forget_window(window.app_handle(), window.label());
                diagnostics::forget_window(window.app_handle(), window.label());
                #[cfg(target_os = "macos")]
                chat_attachments::forget_window(window.app_handle(), window.label());
                dictation::forget_window(window.app_handle(), window.label());
            }
        });

    #[cfg(desktop)]
    let builder = builder.manage(document_original::Copies::default());

    #[cfg(target_os = "macos")]
    let builder = builder.manage(chat_attachments::FileDrops::default());

    #[cfg(not(feature = "native-smoke"))]
    let builder = builder
        .manage(sync_account::Service::capture())
        .on_page_load(|webview, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Started {
                #[cfg(any(target_vendor = "apple", windows))]
                webview
                    .app_handle()
                    .state::<sync_account::pairing_ipc::Sessions>()
                    .close(webview.label());
                updates::window_changed(webview.app_handle(), webview.label());
                recovery::window_changed(webview.app_handle(), webview.label());
                webview
                    .app_handle()
                    .state::<ai_conversations::Conversations>()
                    .detach_window(webview.label());
                plugin_preview::forget_window(webview.app_handle(), webview.label());
                diagnostics::forget_window(webview.app_handle(), webview.label());
                #[cfg(target_os = "macos")]
                chat_attachments::forget_window(webview.app_handle(), webview.label());
                dictation::forget_window(webview.app_handle(), webview.label());
            }
        })
        .setup(|app| {
            #[cfg(ios_shell_device_smoke)]
            {
                let test = ios_shell_device::Test::claim(app.handle())?;
                workspaces::setup(app.handle())?;
                test.start(app.handle().clone());
            }
            #[cfg(not(ios_shell_device_smoke))]
            {
                #[cfg(target_os = "ios")]
                situate_host::capture_device_family();
                analytics::setup(app.handle());
                diagnostics::setup(app.handle());
                document_thumbnails::setup(app.handle());
                dictation::setup(app.handle());
                ai::setup_model_metadata(app.handle());
                #[cfg(any(desktop, target_os = "ios"))]
                sync_account::resume_sign_outs(app.handle());
                workspaces::setup(app.handle())?;
                plugin_scheduling::start(app.handle().clone());
                updates::setup(app.handle());
            }
            Ok(())
        });
    #[cfg(not(any(feature = "native-smoke", ios_shell_device_smoke)))]
    let builder = builder.invoke_handler(application_handler![]);

    #[cfg(feature = "native-smoke")]
    let builder = native_smoke::configure(builder);

    #[allow(unused_mut)]
    let mut context = tauri::generate_context!();
    #[cfg(sync_smoke)]
    native_smoke::sync::prepare_context(&mut context)
        .expect("configure isolated synchronization smoke");
    #[cfg(target_os = "macos")]
    for window in &mut context.config_mut().app.windows {
        if window.label == "main" {
            // Supply the native WebView configuration before loading any content.
            window.create = false;
        }
    }

    let app = builder.build(context).expect("could not run Situate");
    #[cfg(any(target_os = "macos", windows))]
    let _wake = sync_account::setup::exchange::runtime::observe_wake(app.handle());
    #[cfg(target_os = "macos")]
    let _shutdown = updates::observe_shutdown(app.handle());
    app.run(|app, event| {
        if let tauri::RunEvent::ExitRequested { ref api, .. } = event {
            lifecycle::exit_requested(app, api);
        }
        if matches!(event, tauri::RunEvent::Exit) {
            diagnostics::shutdown(app);
            #[cfg(desktop)]
            app.state::<document_original::Copies>().clear();
        }
        #[cfg(feature = "native-smoke")]
        if matches!(event, tauri::RunEvent::Exit) {
            agent_e2e::cleanup_on_exit();
        }
    });
}

// The test harness owns main, so the isolated child enters through its test filter.
#[cfg(all(test, windows))]
#[test]
fn situate_pack_worker_v1() {
    use situate_host::{PackWorker, PackWorkerHost};
    let code = situate_core::sync_pack::run_pack_preflight_worker();
    if PackWorker::is_isolated() {
        std::process::exit(i32::from(code != Some(std::process::ExitCode::SUCCESS)));
    }
    assert_ne!(code, Some(std::process::ExitCode::SUCCESS));
}
