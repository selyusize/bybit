#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "Использование: futures-lab goal|sizing SCENARIO_JSON; screen DATASET_ROOT SCENARIO_JSON JOURNAL_NDJSON; verify-screen JOURNAL_NDJSON; report JOURNAL_NDJSON [FX_SCENARIOS_JSON]"
    )]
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
    #[error("Неизвестный инструмент")]
    UnknownInstrument,
    #[error("Некорректная спецификация инструмента")]
    InvalidInstrument,
    #[error("Некорректный снимок тикера")]
    InvalidTicker,
    #[error("Некорректные уровни риска")]
    InvalidRiskTier,
    #[error("Рыночный снимок устарел или имеет некорректное время")]
    ExpiredSnapshot,
    #[error("Недопустимый публичный адрес Bybit")]
    MarketEndpoint,
    #[error("Ошибка транспорта публичного API")]
    MarketTransport,
    #[error("Не удалось сохранить сырой ответ API")]
    MarketArchive,
    #[error("Ответ API превышает допустимый размер")]
    MarketResponseTooLarge,
    #[error("Публичный API вернул HTTP {0}")]
    MarketHttp(u16),
    #[error("Публичный API вернул код {0}")]
    MarketApi(i64),
    #[error("Некорректный формат ответа API")]
    MarketDecode,
    #[error("Публичный снимок неполон")]
    IncompleteMarket,
    #[error("Недопустимый диапазон, интервал или размер страницы истории")]
    InvalidHistoryRange,
    #[error("История содержит ещё не закрытый бар или некорректное время ответа")]
    UnclosedHistory,
    #[error("Нарушена монотонность часов при чтении истории")]
    HistoryClock,
    #[error("Некорректная страница исторических свечей")]
    InvalidHistoryPage,
    #[error("Пропуск свечи {0} с начала {1} UTC ms")]
    HistoryGap(&'static str, u64),
    #[error("Конфликт тела свечи {0} с начала {1} UTC ms")]
    HistoryConflict(&'static str, u64),
    #[error("Некорректная история расчётных ставок funding")]
    InvalidFundingHistory,
    #[error("Некорректная версия исторических условий")]
    InvalidTerms,
    #[error("Некорректный диапазон отчёта пригодности или входные данные")]
    InvalidAssessment,
    #[error("Недопустимый набор данных или запись")]
    InvalidDataset,
    #[error("Нарушена целостность закрытого набора")]
    DatasetIntegrity,
    #[error("Хранилище набора недоступно")]
    DatasetStorage,
    #[error("Превышен допустимый размер набора или сегмента")]
    DatasetLimit,
    #[error("Чтение запечатанного контроля до отдельного этапа запрещено")]
    DatasetSealed,
    #[error("Нарушена монотонность часов воспроизведения")]
    ReplayClock,
    #[error("Некорректный источник воспроизведения")]
    ReplaySource,
    #[error("Контрольная позиция воспроизведения не соответствует набору или журналу")]
    ReplayCheckpoint,
    #[error("Недопустимый виртуальный кошелёк или событие")]
    InvalidLedger,
    #[error("Конфликт идентичности или ревизии операции")]
    LedgerConflict,
    #[error("Нарушена временная последовательность журнала")]
    LedgerClock,
    #[error("Недопустимый переход виртуальной позиции")]
    LedgerPosition,
    #[error("Недостаточно свободных средств для открытия")]
    LedgerFunds,
    #[error("Нарушена целостность журнала кошелька")]
    LedgerIntegrity,
    #[error("Хранилище журнала недоступно; требуется сверка")]
    LedgerStorage,
    #[error("Журнал уже открыт другим писателем")]
    LedgerBusy,
    #[error("Превышен допустимый размер журнала")]
    LedgerLimit,
    #[error("Некорректное свидетельство расчёта funding, mark или граница полноты fills")]
    LedgerFunding,
    #[error("Нет возможной позиции указанного открытия для расчёта funding")]
    LedgerFundingPosition,
    #[error("Некорректный сценарий первичного расчёта количества")]
    InvalidSizingScenario,
    #[error("Неподдерживаемая версия изолированной маржи или режим")]
    UnsupportedMarginMode,
    #[error("Недостоверный снимок позиции, mark или параметры модели маржи")]
    InvalidMargin,
    #[error("Нет пригодного уровня риска для номинала или точной лестницы")]
    MarginTierCoverage,
    #[error("Нет известных на момент решения комиссий или уровней риска")]
    MarginTerms,
    #[error("Некорректный инструмент, вид, период или тело часовой свечи")]
    InvalidTrendCandle,
    #[error("Нарушена последовательность времени доступности или решения F1")]
    TrendClock,
    #[error("Недостоверный вход или переход виртуальной защиты F1")]
    InvalidProtection,
    #[error("Недостоверные входы модели стоимости виртуального лота")]
    InvalidLotCost,
    #[error("Нет согласованных на момент решения комиссий или расписания funding")]
    LotCostTerms,
    #[error("Нет полного доступного тридцатидневного ряда ставок funding")]
    LotCostHistory,
    #[error("Некорректные входы сетки размера F1")]
    InvalidF1Size,
    #[error("Сетка F1 превышает лимит проверок; размер не выбран")]
    F1GridLimit,
    #[error("Некорректная конфигурация или идентификатор лимитов F1")]
    InvalidLimits,
    #[error("Время решения лимитов нарушает порядок")]
    LimitsClock,
    #[error("Недостоверный журнал или закреплённый префикс лимитов")]
    LimitsIntegrity,
    #[error("Журнал лимитов недоступен")]
    LimitsStorage,
    #[error("Журнал лимитов занят другим писателем")]
    LimitsBusy,
    #[error("Недопустимый переход допуска виртуальной позиции или неполная сверка")]
    InvalidPositionGate,
    #[error("Превышен допустимый размер журнала лимитов")]
    LimitsCapacity,
    #[error("Некорректные данные сценария исторического скрининга")]
    InvalidScreen,
    #[error("Некорректный сценарий рублёвой конвертации или привязка к журналу")]
    InvalidReportFx,
    #[error("Некорректный сценарный список внешних расходов")]
    InvalidReportExpenses,
    #[error("Не удалось записать или открыть журнал скрининга (существующий файл не заменяется)")]
    ScreenJournalStorage,
    #[error("Нарушена целостность журнала скрининга")]
    ScreenJournalIntegrity,
    #[error("Превышен допустимый размер журнала скрининга")]
    ScreenJournalLimit,
    #[error("Некорректная геометрия времени окна исследования")]
    InvalidValidationTiming,
    #[error("Набор не соответствует выбранному окну исследования")]
    ValidationFoldMismatch,
}
