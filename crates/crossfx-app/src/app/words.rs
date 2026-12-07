//! What a notice says, kept as what it says rather than as a finished text (finding o2 of 1.1.0): a
//! notice that waits for the window, stands in it or waits for the desktop is put into words when
//! it is shown, in the language in force then, so that none is ever in another language than the
//! window.

use std::fmt;
use std::sync::Arc;

use super::App;

/// The words of one notice.
#[derive(Clone)]
pub(super) enum Said {
    /// A finished text, in the language it was made in.
    Text(String),
    /// Made anew each time, from what it is about.
    Made(Arc<dyn Fn() -> String + Send + Sync>),
}

/// The words of a notice: a finished text, or what makes one in the language in force.
///
/// Two are equal when they say the same now.
#[derive(Clone)]
pub struct Words(Said);

impl Words {
    /// Words made by `make` each time they are shown.
    pub fn new(make: impl Fn() -> String + Send + Sync + 'static) -> Self {
        Self(Said::Made(Arc::new(make)))
    }

    /// The text, in the language in force where it can be.
    #[must_use]
    pub fn text(&self) -> String {
        match &self.0 {
            Said::Text(text) => text.clone(),
            Said::Made(make) => make(),
        }
    }

    /// Whether the text follows the language.
    const fn follows_the_language(&self) -> bool {
        matches!(self.0, Said::Made(_))
    }
}

impl From<String> for Words {
    fn from(text: String) -> Self {
        Self(Said::Text(text))
    }
}

impl From<&str> for Words {
    fn from(text: &str) -> Self {
        Self(Said::Text(text.to_owned()))
    }
}

impl PartialEq for Words {
    fn eq(&self, other: &Self) -> bool {
        self.text() == other.text()
    }
}

impl Eq for Words {}

impl fmt::Debug for Words {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.text(), f)
    }
}

impl App {
    /// Put a notice up without telling the stream, which heard of it when it was raised.
    pub(super) fn put_up(&mut self, words: impl Into<Words>) -> String {
        let words = words.into();
        let text = words.text();
        self.state.notify(text.clone());
        self.notice_up = Some((text.clone(), words));
        text
    }

    /// Whether the notice up is the one of these words.
    pub(super) fn is_up(&self, words: &Words) -> bool {
        self.state.notification.as_deref() == Some(words.text().as_str())
    }

    /// The language in force changed: the window draws itself in it, and what the application keeps
    /// ready-made is made again. The notice up changes with it, its time and its button kept, or
    /// goes if its words cannot; the stream, which was told of it, is not told again. What waits is
    /// put into words when it is shown.
    pub(super) fn language_changed(&mut self) {
        // The tray's labels and tip are built in the language in force.
        self.tray_stale = true;
        self.reflect_speed();
        let up = self.notice_up.take();
        let Some(shown) = self.state.notification.clone() else {
            return;
        };
        match up {
            Some((text, words)) if text == shown && words.follows_the_language() => {
                let now = words.text();
                if let Some((stamped, _)) = &mut self.state.notice_clock
                    && *stamped == shown
                {
                    stamped.clone_from(&now);
                }
                self.state.notification = Some(now.clone());
                self.notice_up = Some((now, words));
            }
            _ => self.state.dismiss_notification(),
        }
    }
}

#[cfg(test)]
mod tests;
