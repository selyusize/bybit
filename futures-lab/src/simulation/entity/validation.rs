#[allow(clippy::module_inception)]
mod validation;

pub use validation::{
    FoldEntryDecision, FoldEntryTiming, FoldExitTiming, FoldOutcomeDecision, FoldOutcomeTiming,
    FoldTimestamp, FoldWindow, SelectionFold,
};
