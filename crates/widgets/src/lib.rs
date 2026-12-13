pub mod audio;
pub mod backup;
pub mod bluetooth;
pub mod brightness;
pub mod clipboard;
pub mod display;
pub mod media;
pub mod network;
pub mod notifications;
pub mod power;
pub mod rename;
pub mod tiles;
pub mod users;

/// A page's default (Helm spec §4.2): the widget that takes focus, and what
/// Enter does there when the page was typed, if anything.
pub type PageDefault = (gtk4::Widget, Option<std::rc::Rc<dyn Fn()>>);

/// A Helm tile's status line, told the text and the on state on each draw.
pub type TileStatus = std::cell::RefCell<Option<Box<dyn Fn(&str, Option<bool>)>>>;
