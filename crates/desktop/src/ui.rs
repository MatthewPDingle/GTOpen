//! What the user sees of the app itself: an icon beside the clock (Windows) or
//! in the Dock (Mac) with a menu, and a message when something is wrong.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
use muda as menu;
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use tao::{
    event::{Event, StartCause},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
};
#[cfg(windows)]
use tray_icon::{menu, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::{places::Places, server::Server};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Wish {
    OpenPage,
    OpenSaves,
    Quit,
}

/// Both go when the app quits: the event loop ends the program without
/// dropping anything, and an icon left behind would stay beside the clock.
struct App {
    server: Server,
    _icon: Option<Icon>,
}

pub fn run() {
    // Windows starts a second copy when the user opens GTOpen again. The one
    // that runs shows its page then; a Mac asks it to by itself (`Reopen`).
    #[cfg(windows)]
    let Some(first) = crate::first_copy::FirstCopy::claim() else {
        return;
    };
    let started = Places::find().and_then(|places| Ok((Server::start(&places)?, places)));
    let (server, places) = match started {
        Ok(started) => started,
        Err(why) => return say_trouble(&why),
    };
    let mut app = Some(App {
        server,
        _icon: None,
    });

    let events = EventLoopBuilder::<Wish>::with_user_event().build();
    let wishes = events.create_proxy();
    #[cfg(windows)]
    first.when_opened_again({
        let wishes = wishes.clone();
        move || wishes.send_event(Wish::OpenPage).is_ok()
    });
    events.run(move |event, _, flow| {
        *flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_secs(1));
        let Some(running) = app.as_mut() else {
            *flow = ControlFlow::Exit;
            return;
        };
        let wish = match event {
            Event::NewEvents(StartCause::Init) => {
                running._icon = Some(Icon::show(wishes.clone()));
                Wish::OpenPage
            }
            Event::UserEvent(wish) => wish,
            #[cfg(target_os = "macos")]
            Event::Reopen { .. } => Wish::OpenPage,
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) if running.server.ended() => {
                app = None;
                say_trouble(&format!(
                    "GTOpen's solver has stopped, and what was not saved is lost. Open GTOpen \
                     again to go on.\n\nIf it keeps happening, please report it with this \
                     file:\n{}",
                    places.log().display()
                ));
                return;
            }
            // the Dock and a shutdown end the app without asking `Quit`
            Event::LoopDestroyed => {
                app = None;
                return;
            }
            _ => return,
        };
        match wish {
            Wish::OpenPage => show(running.server.address()),
            Wish::OpenSaves => show(places.saves()),
            Wish::Quit if sure() => app = None,
            Wish::Quit => {}
        }
    });
}

fn show(what: impl AsRef<std::ffi::OsStr>) {
    if let Err(why) = open::that_detached(what.as_ref()) {
        let what = what.as_ref().to_string_lossy();
        say_trouble(&format!("{what} could not be opened: {why}"));
    }
}

fn say_trouble(text: &str) {
    MessageDialog::new()
        .set_level(MessageLevel::Error)
        .set_title("GTOpen")
        .set_description(text)
        .show();
}

fn sure() -> bool {
    let answer = MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title("Quit GTOpen?")
        .set_description("A solve that is running stops, and what you have not saved is lost.")
        .set_buttons(MessageButtons::YesNo)
        .show();
    answer == MessageDialogResult::Yes
}

/// The menu, the same on both systems.
fn wishes_menu(wishes: EventLoopProxy<Wish>) -> menu::Submenu {
    let choices = [
        ("Open GTOpen", Wish::OpenPage),
        ("Open the folder with your saves", Wish::OpenSaves),
        ("Quit GTOpen", Wish::Quit),
    ];
    let items = choices.map(|(text, wish)| {
        let key = (wish == Wish::Quit && cfg!(target_os = "macos"))
            .then(|| "Cmd+Q".parse().expect("a key the menu knows"));
        (menu::MenuItem::new(text, true, key), wish)
    });
    let all = menu::Submenu::new("GTOpen", true);
    for (item, _) in &items {
        all.append(item).ok();
    }
    let known = items.map(|(item, wish)| (item.id().clone(), wish));
    menu::MenuEvent::set_event_handler(Some(Arc::new(move |event: menu::MenuEvent| {
        if let Some((_, wish)) = known.iter().find(|(id, _)| *id == event.id) {
            wishes.send_event(*wish).ok();
        }
    })));
    all
}

/// The app's menu, at the top of the screen while the app is in front.
#[cfg(target_os = "macos")]
struct Icon(#[allow(dead_code)] menu::Menu);

#[cfg(target_os = "macos")]
impl Icon {
    fn show(wishes: EventLoopProxy<Wish>) -> Icon {
        let bar = menu::Menu::new();
        bar.append(&wishes_menu(wishes)).ok();
        bar.init_for_nsapp();
        Icon(bar)
    }
}

/// The icon beside the clock. A click opens the page, a right click the menu.
#[cfg(windows)]
struct Icon(#[allow(dead_code)] Option<TrayIcon>);

#[cfg(windows)]
impl Icon {
    fn show(wishes: EventLoopProxy<Wish>) -> Icon {
        let clicks = wishes.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                clicks.send_event(Wish::OpenPage).ok();
            }
        }));
        let icon = TrayIconBuilder::new()
            .with_tooltip("GTOpen is running. Click to open it, right-click to quit.")
            .with_menu(Box::new(wishes_menu(wishes)))
            .with_menu_on_left_click(false);
        let icon = match tray_icon::Icon::from_resource(1, None) {
            Ok(picture) => icon.with_icon(picture),
            Err(_) => icon,
        };
        Icon(icon.build().ok())
    }
}
