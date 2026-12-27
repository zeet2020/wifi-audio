//! Tray icon with one tick box per receiver.

use crate::Event;
use ksni::blocking::TrayMethods;
use ksni::menu::{CheckmarkItem, StandardItem};
use std::sync::mpsc::Sender;

pub type Handle = ksni::blocking::Handle<Tray>;

pub struct Tray {
    /// Name and whether it is ticked.
    pub rows: Vec<(String, bool)>,
    events: Sender<Event>,
}

pub fn show(events: Sender<Event>) -> Result<Handle, ksni::Error> {
    // At login we may start before the panel does.
    Tray { rows: Vec::new(), events }.assume_sni_available(true).spawn()
}

impl ksni::Tray for Tray {
    const MENU_ON_ACTIVATE: bool = true;

    fn id(&self) -> String {
        "wifi-audio".into()
    }

    fn title(&self) -> String {
        "WiFi Audio".into()
    }

    fn icon_name(&self) -> String {
        "wifi-audio-symbolic".into() // installed by the package
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let playing: Vec<_> = self.rows.iter().filter(|(_, ticked)| *ticked).map(|(name, _)| name.as_str()).collect();
        let title = match playing[..] {
            [] => "WiFi Audio: no receiver chosen".into(),
            _ => format!("WiFi Audio: {}", playing.join(", ")),
        };
        ksni::ToolTip { title, ..Default::default() }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let note = |text: &str| StandardItem { label: text.into(), enabled: false, ..Default::default() }.into();
        if self.rows.is_empty() {
            return vec![note("No receivers found"), note("Open WiFi Audio on your phone and tap Start")];
        }
        let mut menu = vec![note("Play on")];
        menu.extend(self.rows.iter().cloned().map(|(name, checked)| {
            CheckmarkItem {
                label: name.replace('_', "__"), // a single one marks an access key
                checked,
                activate: Box::new(move |tray: &mut Self, _| {
                    let _ = tray.events.send(Event::Toggle(name.clone()));
                }),
                ..Default::default()
            }
            .into()
        }));
        menu
    }
}
