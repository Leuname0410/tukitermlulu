#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod diagnostics;
mod logging;
mod sessions;
mod sftp;
mod shell_hook;
mod terminal;
mod transfers;
mod tunnel_commands;
mod tunnel_dto;
mod tunnel_emitter;
mod tunnels;
mod ui_log;

use std::fs;
use std::sync::Arc;

use tauri::Manager;
use tuki_adapters::session_repository::SqliteSessionRepository;
use tuki_adapters::ssh_transport::RusshTransport;

use crate::diagnostics::export_diagnostics;
use crate::sessions::{
    create_session, delete_folder, delete_session, duplicate_session, list_folders, list_sessions,
    save_folder, update_session,
};
use crate::sftp::{
    downloads_dir, sftp_chmod, sftp_home, sftp_list, sftp_mkdir, sftp_remove, sftp_rename,
};
use crate::terminal::{AppState, close_tab, connect, disconnect, terminal_resize, terminal_write};
use crate::transfers::{
    cancel_transfer, clear_transfers, enqueue_download, enqueue_upload, list_transfers,
    transfer_worker,
};
use crate::tunnel_commands::{
    auto_start_tunnels, build_tunnel_manager, tunnel_delete, tunnel_list, tunnel_save,
    tunnel_start, tunnel_stop,
};
use crate::tunnel_emitter::TunnelEmitter;
use crate::ui_log::log_ui_error;

fn main() {
    if let Err(error) = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let exe = std::env::current_exe().ok();
            // En macOS no se escribe dentro del .app: rompería el sello de la firma.
            let exe_dir = exe
                .as_deref()
                .and_then(std::path::Path::parent)
                .filter(|_| !cfg!(target_os = "macos"));
            match logging::resolve_log_dir(exe_dir, app.path().app_log_dir().ok()) {
                Some(log_dir) => {
                    match logging::init(&log_dir) {
                        Ok(guard) => {
                            app.manage(guard);
                        }
                        Err(error) => eprintln!("warning: file logging disabled: {error}"),
                    }
                    app.manage(logging::LogDir(log_dir));
                }
                None => eprintln!("warning: log directory unavailable"),
            }
            let data_dir = app.path().app_data_dir()?;
            fs::create_dir_all(&data_dir)?;
            let known_hosts_path = data_dir.join("known_hosts");
            let repository = SqliteSessionRepository::open(&data_dir.join("sessions.db"))?;
            let tunnel_repository = repository.clone();
            let state = AppState::new(RusshTransport::new(), known_hosts_path.clone(), repository);
            let transfers = Arc::clone(&state.transfers);
            let notify = Arc::clone(&state.notify);
            let fs = state.fs.clone();
            app.manage(state);
            tauri::async_runtime::spawn(transfer_worker(
                transfers,
                notify,
                fs,
                Arc::new(app.handle().clone()),
            ));
            let tunnel_emitter = Arc::new(TunnelEmitter::new(Arc::new(app.handle().clone())));
            let tunnel_manager = Arc::new(build_tunnel_manager(
                &RusshTransport::new(),
                known_hosts_path,
                Arc::clone(&tunnel_emitter),
            ));
            app.manage(Arc::clone(&tunnel_emitter));
            app.manage(Arc::clone(&tunnel_manager));
            tauri::async_runtime::spawn(auto_start_tunnels(
                tunnel_repository,
                tunnel_manager,
                tunnel_emitter,
            ));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            connect,
            terminal_write,
            terminal_resize,
            disconnect,
            close_tab,
            list_sessions,
            create_session,
            update_session,
            duplicate_session,
            delete_session,
            list_folders,
            save_folder,
            delete_folder,
            enqueue_download,
            enqueue_upload,
            cancel_transfer,
            clear_transfers,
            list_transfers,
            tunnel_list,
            tunnel_save,
            tunnel_delete,
            tunnel_start,
            tunnel_stop,
            crate::tunnel_commands::tunnel_cancel,
            sftp_home,
            sftp_list,
            sftp_mkdir,
            sftp_rename,
            sftp_remove,
            sftp_chmod,
            downloads_dir,
            export_diagnostics,
            log_ui_error
        ])
        .run(tauri::generate_context!())
    {
        eprintln!("error while running tauri application: {error}");
        std::process::exit(1);
    }
}
