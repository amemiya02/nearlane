//! Small pieces that several parts of the interface use. How they look is in style.css.

use adw::prelude::*;
use gtk::accessible::Property;
use gtk::{gdk, gio, glib, gsk, pango};
use nearlane_core::Device;

/// Follow the system's light or dark appearance.
pub fn load_style() {
    let provider = gtk::CssProvider::new();
    let display = gdk::Display::default().expect("GTK has started");
    gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let load = move |manager: &adw::StyleManager| {
        let brand = if manager.is_dark() { "#F05432" } else { "#D93B18" };
        provider.load_from_string(&format!("@define-color brand {brand};\n{}", include_str!("style.css")));
    };
    let manager = adw::StyleManager::default();
    load(&manager);
    manager.connect_dark_notify(load);
}

pub fn row(classes: &[&str], children: &[&dyn AsRef<gtk::Widget>]) -> gtk::Box {
    boxed(gtk::Orientation::Horizontal, classes, children)
}

pub fn column(classes: &[&str], children: &[&dyn AsRef<gtk::Widget>]) -> gtk::Box {
    boxed(gtk::Orientation::Vertical, classes, children)
}

fn boxed(orientation: gtk::Orientation, classes: &[&str], children: &[&dyn AsRef<gtk::Widget>]) -> gtk::Box {
    let parent = gtk::Box::builder().orientation(orientation).css_classes(classes.to_vec()).build();
    for child in children {
        parent.append(child.as_ref());
    }
    parent
}

/// One line. The middle of long names gives way, because their ends tell more.
pub fn line(text: &str, classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::builder().label(text).xalign(0.0).css_classes(classes.to_vec());
    label.ellipsize(pango::EllipsizeMode::Middle).build()
}

pub fn paragraph(text: &str, classes: &[&str]) -> gtk::Label {
    let label = gtk::Label::builder().label(text).xalign(0.0).css_classes(classes.to_vec());
    label.wrap(true).wrap_mode(pango::WrapMode::WordChar).build()
}

/// The code that two people compare, spaced so that it is easy to read aloud.
pub fn code(code: &str) -> gtk::Label {
    let label = line(&spaced(code), &["code"]);
    let digits: Vec<String> = code.chars().map(String::from).collect();
    label.update_property(&[Property::Label(&digits.join(" "))]);
    label
}

pub fn spaced(code: &str) -> String {
    code.split_at_checked(3).map_or(code.to_owned(), |(start, end)| format!("{start} {end}"))
}

pub fn icon_button(icon: &str, label: &str, action: &str, id: Option<&str>) -> gtk::Button {
    let button = gtk::Button::builder().icon_name(icon).tooltip_text(label).css_classes(["flat"]);
    let button = button.valign(gtk::Align::Center).action_name(action).build();
    button.set_action_target_value(id.map(ToVariant::to_variant).as_ref());
    button.update_property(&[Property::Label(label)]);
    button
}

pub fn text_button(label: &str, action: &str, id: Option<&str>, classes: &[&str]) -> gtk::Button {
    let button = gtk::Button::builder().label(label).css_classes(classes.to_vec()).action_name(action).build();
    button.set_action_target_value(id.map(ToVariant::to_variant).as_ref());
    button
}

pub fn add_to_menu(menu: &gio::Menu, label: &str, action: &str, id: &str) {
    let item = gio::MenuItem::new(Some(label), None);
    item.set_action_and_target_value(Some(action), Some(&id.to_variant()));
    menu.append_item(&item);
}

/// Open a menu on a right click, a long press and the menu key.
pub fn set_context_menu(widget: &impl IsA<gtk::Widget>, menu: impl Fn() -> gio::Menu + 'static) {
    let open = std::rc::Rc::new(move |widget: &gtk::Widget, place: Option<(f64, f64)>| {
        let popover = gtk::PopoverMenu::from_model(Some(&menu()));
        popover.set_has_arrow(place.is_none());
        popover.set_pointing_to(place.map(|(x, y)| gdk::Rectangle::new(x as i32, y as i32, 1, 1)).as_ref());
        popover.set_parent(widget);
        // The chosen action still needs the menu's place in the window.
        popover.connect_closed(|popover| {
            glib::idle_add_local_once(glib::clone!(
                #[strong]
                popover,
                move || popover.unparent()
            ));
        });
        popover.popup();
    });

    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    click.connect_pressed(glib::clone!(
        #[strong]
        open,
        move |click, _, x, y| open(&click.widget().expect("belongs to a widget"), Some((x, y)))
    ));
    widget.add_controller(click);

    let press = gtk::GestureLongPress::builder().touch_only(true).build();
    press.connect_pressed(glib::clone!(
        #[strong]
        open,
        move |press, x, y| open(&press.widget().expect("belongs to a widget"), Some((x, y)))
    ));
    widget.add_controller(press);

    let keys = gtk::ShortcutController::new();
    let action = gtk::CallbackAction::new(move |widget, _| {
        open(widget, None);
        glib::Propagation::Stop
    });
    keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string("Menu|<Shift>F10"), Some(action)));
    widget.add_controller(keys);
}

/// Take files that are dropped on a widget.
pub fn accept_files(widget: &impl IsA<gtk::Widget>, add: impl Fn(Vec<gio::File>) + 'static) -> gtk::DropTarget {
    let target = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
    // Before the text field, which would take the names of the files as text.
    target.set_propagation_phase(gtk::PropagationPhase::Capture);
    target.connect_drop(move |_, value, _, _| {
        let files = value.get::<gdk::FileList>().map(|list| list.files()).unwrap_or_default();
        let any = !files.is_empty();
        add(files);
        any
    });
    widget.add_controller(target.clone());
    target
}

/// Two devices touching, from assets/brand/nearlane-symbol-black.svg.
pub fn brand_mark() -> gtk::DrawingArea {
    const MARK: &str = "M46 124H98A26 26 0 0 0 124 98V46A20 20 0 0 1 144 26H210A20 20 0 0 1 230 46V112A20 20 0 0 1 \
        210 132H158A26 26 0 0 0 132 158V210A20 20 0 0 1 112 230H46A20 20 0 0 1 26 210V144A20 20 0 0 1 46 124Z";
    let path = gsk::Path::parse(MARK).expect("a valid path");
    let area = gtk::DrawingArea::builder().content_width(20).content_height(20).css_classes(["brand"]).build();
    area.set_valign(gtk::Align::Center);
    area.set_draw_func(move |area, context, width, height| {
        context.scale(f64::from(width) / 256.0, f64::from(height) / 256.0);
        context.set_source_color(&area.color());
        path.to_cairo(context);
        let _ = context.fill();
    });
    area
}

/// Stands for a device: coloured for the user's own ones, pale while away.
pub struct Badge {
    pub root: gtk::Box,
    icon: gtk::Image,
    letter: gtk::Label,
}

impl Badge {
    pub fn new() -> Self {
        let (icon, letter) = (gtk::Image::builder().hexpand(true).build(), gtk::Label::builder().hexpand(true).build());
        let root = row(&["badge"], &[&icon, &letter]);
        root.set_valign(gtk::Align::Center);
        // Only its content fills it.
        root.set_hexpand(false);
        root.set_accessible_role(gtk::AccessibleRole::Presentation);
        Self { root, icon, letter }
    }

    pub fn update(&self, device: &Device) {
        let own = device.trusted.then_some("own");
        let away = (!device.online).then_some("away");
        self.root.set_css_classes(&[Some("badge"), own, away].into_iter().flatten().collect::<Vec<_>>());
        let icon = icon_for(&device.name);
        self.icon.set_visible(icon.is_some());
        self.icon.set_icon_name(icon);
        self.letter.set_visible(icon.is_none());
        self.letter.set_label(&device.name.chars().take(1).flat_map(char::to_uppercase).collect::<String>());
    }
}

/// Devices do not say what they are, but their names often do.
fn icon_for(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    let kinds = [
        ("tablet-symbolic", &["ipad", "tablet"][..]),
        ("phone-symbolic", &["phone", "pixel", "galaxy"]),
        ("computer-symbolic", &["mac", "laptop", "thinkpad", "surface", "desktop", "computer"]),
    ];
    kinds.into_iter().find(|(_, words)| words.iter().any(|word| name.contains(word))).map(|(icon, _)| icon)
}
