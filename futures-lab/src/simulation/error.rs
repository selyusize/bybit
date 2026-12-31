#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Использование: futures-lab goal SCENARIO_JSON; остальные режимы недоступны")]
    Usage,
    #[error("Не удалось прочитать файл сценария")]
    ReadScenario,
    #[error("Некорректный JSON сценария")]
    InvalidScenario,
    #[error("Начальный капитал должен быть положительным, в рублях с точностью до копейки")]
    InvalidCapital,
    #[error("Недельная доходность должна быть не меньше -100%, с точностью до шести знаков")]
    InvalidReturn,
    #[error("Сценарий должен содержать не более 52 полных недель")]
    InvalidWeeks,
    #[error("Расчёт выходит за пределы представимых десятичных чисел")]
    Arithmetic,
}
