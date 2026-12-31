#[derive(Clone, Copy, Debug)]
pub struct Command<'a> {
    pub symbol: &'a str,
    pub start_ms: u64,
    pub end_ms: u64,
    pub page_size: u16,
}
