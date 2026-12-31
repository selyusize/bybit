use crate::simulation::{
    entity::limits::{LimitBook, LimitObservation},
    port::limits::Journal,
};

pub(crate) struct Command<'a, J: Journal> {
    pub book: &'a mut LimitBook,
    pub journal: &'a mut J,
    pub observation: LimitObservation,
}
