use std::path::Path;

pub(crate) struct Query<'a> {
    pub path: &'a Path,
    pub fx_path: Option<&'a Path>,
}
