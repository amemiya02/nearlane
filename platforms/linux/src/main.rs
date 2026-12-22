//! Nearlane for Linux. The background service does the work, this shows it.

mod activity;
mod app;
mod approvals;
mod autostart;
mod composer;
mod devices;
mod engine;
mod notifier;
mod pairing;
mod rows;
mod service;
mod settings;
mod widgets;
mod window;

use adw::prelude::*;
use gtk::{gio, glib};
use nearlane_ipc::Words;

pub const APP_ID: &str = "app.nearlane.Nearlane";

fn main() -> glib::ExitCode {
    let words = Words::detect(None);
    glib::set_application_name(words.app_name());
    // Further instances only pass on their command line to the first one.
    let flags = gio::ApplicationFlags::HANDLES_COMMAND_LINE;
    let gtk = adw::Application::builder().application_id(APP_ID).flags(flags).build();
    for (name, description) in [("send", words.share_title()), ("background", words.settings_login_hint())] {
        gtk.add_main_option(name, 0.into(), glib::OptionFlags::NONE, glib::OptionArg::None, description, None);
    }
    let app = app::App::new(gtk.clone(), words);
    gtk.connect_startup(glib::clone!(
        #[strong]
        app,
        move |_| app.start()
    ));
    gtk.connect_command_line(glib::clone!(
        #[strong]
        app,
        move |_, line| {
            app.open(&line.arguments()[1..], line);
            if !line.options_dict().contains("background") {
                app.show();
            }
            glib::ExitCode::SUCCESS
        }
    ));
    gtk.connect_activate(glib::clone!(
        #[strong]
        app,
        move |_| app.show()
    ));
    gtk.connect_shutdown(move |_| app.stop());
    gtk.run()
}
