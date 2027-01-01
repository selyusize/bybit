mod reader;
mod writer;

pub(crate) use reader::verify;
pub(crate) use writer::LocalJournal;

const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
const MAX_JOURNAL_BYTES: u64 = 16 * 1024 * 1024 * 1024;

mod report;
pub(crate) use report::LocalReportSource;
