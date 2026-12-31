pub(crate) struct Command<'a> {
    pub symbol: &'a str,
    pub max_age_ms: u64,
}
