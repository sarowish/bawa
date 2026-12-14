use crossterm::event::Event as CrosstermEvent;

pub enum Event {
    Crossterm(CrosstermEvent),
    /// The library's watch found changes to catch up with, or catching up
    /// should be tried again.
    LibraryChanged,
    ClearMessage,
}
