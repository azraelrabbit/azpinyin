#[cfg(windows)]
mod win_d2d;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupAction {
    SelectCandidate(usize),
    PagePrev,
    PageNext,
}

#[cfg(windows)]
pub use win_d2d::CandidatePopup;

#[cfg(not(windows))]
pub struct CandidatePopup;
