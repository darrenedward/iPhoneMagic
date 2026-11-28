#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args().any(|arg| arg == "--device-monitor") {
        iphonemagic_gui_lib::run_device_monitor();
    } else {
        iphonemagic_gui_lib::run()
    }
}
