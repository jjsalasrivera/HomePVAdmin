//! Estado de la aplicación independiente de la interfaz.
//!
//! Toda escritura pasa por `prepare_command` (preflight) y por un modal de
//! confirmación. No existe ningún atajo que envíe un comando directamente.

use chrono::{DateTime, Local, NaiveDate};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc;
use tracing::debug;

use crate::config::Config;
use crate::history::{History, Sample};
use crate::huawei::{CommandOutcome, ExportCommand, ExportState, Snapshot};
use crate::logging;
use crate::poller::{AppEvent, PollerCommand};

const HISTORY_CAPACITY: usize = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Dashboard,
    Pv,
    History,
    Control,
    Diagnostics,
    Help,
}

pub const SCREENS: [Screen; 6] = [
    Screen::Dashboard,
    Screen::Pv,
    Screen::History,
    Screen::Control,
    Screen::Diagnostics,
    Screen::Help,
];

impl Screen {
    pub fn title(self) -> &'static str {
        match self {
            Screen::Dashboard => "Panel",
            Screen::Pv => "PV / AC",
            Screen::History => "Histórico",
            Screen::Control => "Control",
            Screen::Diagnostics => "Diagnóstico",
            Screen::Help => "Ayuda",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Screen::Dashboard => "1",
            Screen::Pv => "2",
            Screen::History => "3",
            Screen::Control => "4",
            Screen::Diagnostics => "5",
            Screen::Help => "6",
        }
    }

    pub fn next(self) -> Self {
        let index = SCREENS
            .iter()
            .position(|screen| *screen == self)
            .unwrap_or(0);
        SCREENS[(index + 1) % SCREENS.len()]
    }

    pub fn previous(self) -> Self {
        let index = SCREENS
            .iter()
            .position(|screen| *screen == self)
            .unwrap_or(0);
        SCREENS[(index + SCREENS.len() - 1) % SCREENS.len()]
    }

    pub fn from_shortcut(character: char) -> Option<Self> {
        match character {
            '1' => Some(Screen::Dashboard),
            '2' => Some(Screen::Pv),
            '3' => Some(Screen::History),
            '4' => Some(Screen::Control),
            '5' => Some(Screen::Diagnostics),
            '6' => Some(Screen::Help),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Online,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Success,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct EventLine {
    pub at: DateTime<Local>,
    pub level: Level,
    pub text: String,
}

#[derive(Debug, Clone)]
pub enum Session {
    Unknown,
    Active,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Watts,
    Percent,
}

#[derive(Debug, Clone)]
pub struct Prompt {
    pub kind: PromptKind,
    pub input: String,
    pub error: Option<String>,
}

impl Prompt {
    pub fn new(kind: PromptKind) -> Self {
        Self {
            kind,
            input: String::new(),
            error: None,
        }
    }

    pub fn title(&self) -> &'static str {
        match self.kind {
            PromptKind::Watts => "Límite de exportación en vatios",
            PromptKind::Percent => "Límite de exportación en porcentaje",
        }
    }

    pub fn hint(&self) -> &'static str {
        match self.kind {
            PromptKind::Watts => "Escribe los vatios máximos a verter a la red (entero).",
            PromptKind::Percent => "Escribe el porcentaje de potencia (0.1 a 100.0).",
        }
    }

    pub fn build(&self) -> Result<ExportCommand, String> {
        let raw = self.input.trim().replace(',', ".");
        if raw.is_empty() {
            return Err("escribe un número antes de continuar".to_string());
        }
        match self.kind {
            PromptKind::Watts => {
                let watts: u32 = raw
                    .parse()
                    .map_err(|_| "los vatios deben ser un número entero".to_string())?;
                Ok(ExportCommand::SetWatts(watts))
            }
            PromptKind::Percent => {
                let percent: f64 = raw
                    .parse()
                    .map_err(|_| "el porcentaje debe ser un número".to_string())?;
                Ok(ExportCommand::SetPercent(percent))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Confirm {
    pub command: ExportCommand,
    pub before: ExportState,
    pub send_focus: bool,
}

impl Confirm {
    pub fn new(command: ExportCommand, before: ExportState) -> Self {
        Self {
            command,
            before,
            send_focus: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Typed {
    pub confirm: Confirm,
    pub input: String,
    pub error: Option<String>,
}

#[derive(Debug)]
pub enum Modal {
    Prompt(Prompt),
    Confirm(Confirm),
    Typed(Typed),
    Result(Box<CommandOutcome>),
    Message {
        title: String,
        body: String,
        level: Level,
    },
}

pub struct App {
    pub config: Config,
    pub screen: Screen,
    pub connection: ConnectionState,
    pub session: Session,
    pub last_error: Option<String>,
    pub snapshot: Option<Snapshot>,
    pub history: History,
    pub history_date: NaiveDate,
    pub today_history: History,
    today_date: NaiveDate,
    pub events: Vec<EventLine>,
    pub modal: Option<Modal>,
    pub write_armed: bool,
    pub sending: Option<String>,
    pub last_outcome: Option<CommandOutcome>,
    pub started: DateTime<Local>,
    pub should_quit: bool,
    pub updated_at: Option<DateTime<Local>>,
}

impl App {
    pub fn new(config: Config) -> Self {
        let today = Local::now().date_naive();
        let mut app = Self {
            config,
            screen: Screen::Dashboard,
            connection: ConnectionState::Connecting,
            session: Session::Unknown,
            last_error: None,
            snapshot: None,
            history: History::new(HISTORY_CAPACITY),
            history_date: today,
            today_history: History::new(HISTORY_CAPACITY),
            today_date: today,
            events: Vec::new(),
            modal: None,
            write_armed: false,
            sending: None,
            last_outcome: None,
            started: Local::now(),
            should_quit: false,
            updated_at: None,
        };
        app.add_event(
            Level::Info,
            format!(
                "{} {} iniciado. Pulsa ? para ver la ayuda.",
                crate::APP_NAME,
                crate::APP_VERSION
            ),
        );
        if app.config.control.read_only {
            app.add_event(
                Level::Warn,
                "Modo solo lectura: control.read_only = true en la configuración.",
            );
        }
        app
    }

    pub fn set_today_history(&mut self, samples: Vec<Sample>) {
        let history = History::from_samples(HISTORY_CAPACITY, samples);
        self.today_history = history.clone();
        self.history = history;
    }

    pub fn write_allowed(&self) -> bool {
        !self.config.control.read_only && self.write_armed
    }

    pub fn add_event(&mut self, level: Level, text: impl Into<String>) {
        self.events.push(EventLine {
            at: Local::now(),
            level,
            text: text.into(),
        });
        let overflow = self.events.len().saturating_sub(500);
        if overflow > 0 {
            self.events.drain(0..overflow);
        }
    }

    pub fn handle_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::Connecting => {
                self.connection = ConnectionState::Connecting;
            }
            AppEvent::Connected(info) => {
                self.connection = ConnectionState::Online;
                self.last_error = None;
                self.add_event(
                    Level::Success,
                    format!("Conectado a {} (SN {})", info.display_name(), info.serial),
                );
            }
            AppEvent::Disconnected(error) => {
                let was_online = self.connection != ConnectionState::Offline;
                self.connection = ConnectionState::Offline;
                self.last_error = Some(error.clone());
                if was_online {
                    self.add_event(Level::Error, format!("Sin conexión: {error}"));
                }
            }
            AppEvent::LoginResult(result) => match result {
                Ok(()) => {
                    self.session = Session::Active;
                    self.add_event(Level::Success, "Sesión de instalador iniciada");
                }
                Err(error) => {
                    self.session = Session::Failed(error.clone());
                    self.add_event(
                        Level::Warn,
                        format!("Sesión de instalador no disponible: {error}"),
                    );
                }
            },
            AppEvent::Snapshot(snapshot) => {
                let snapshot = *snapshot;
                self.connection = ConnectionState::Online;
                self.last_error = None;
                self.updated_at = Some(snapshot.at);
                self.record_sample(&snapshot);
                self.snapshot = Some(snapshot);
            }
            AppEvent::CommandProgress(message) => {
                self.sending = Some(message);
            }
            AppEvent::CommandDone(outcome) => {
                let outcome = *outcome;
                self.sending = None;
                let level = if outcome.success {
                    Level::Success
                } else {
                    Level::Error
                };
                self.add_event(level, format!("{}: {}", outcome.label, outcome.message));
                self.last_outcome = Some(outcome.clone());
                self.modal = Some(Modal::Result(Box::new(outcome)));
            }
            AppEvent::Notice(message) => self.add_event(Level::Info, message),
            AppEvent::TelemetryError(error) => {
                self.add_event(Level::Warn, format!("Telemetría: {error}"));
            }
        }
    }

    fn record_sample(&mut self, snapshot: &Snapshot) {
        let pv_w = snapshot.live.input_power_w.unwrap_or(0) as f64;
        let ac_w = snapshot.live.active_power_w.unwrap_or(0) as f64;
        // El medidor da potencia neta desde el punto de vista de la red:
        // positiva = exportamos, negativa = importamos.
        let meter_w = snapshot.net_meter_power_w();
        let (import_w, export_w) = match meter_w {
            Some(power) if power > 0 => (0.0, power as f64),
            Some(power) => ((-power) as f64, 0.0),
            None => (0.0, 0.0),
        };
        // Balance en el punto de medida: consumo = producción AC - vertido neto.
        // Si no hay medidor, mostramos al menos la producción como consumo.
        let house_w = snapshot.house_power_w().unwrap_or(0.0);
        let limit_w = snapshot
            .export
            .as_ref()
            .and_then(|export| match export.mode {
                0 => None,
                5 => Some(0.0),
                6 => Some(export.limit_w.max(0) as f64),
                7 => Some(export.limit_pct / 100.0 * snapshot.info.pmax_or_default() as f64),
                _ => None,
            });
        let (energy_imported_kwh, energy_exported_kwh) = match &snapshot.meter {
            Some(meter) => (meter.energy_imported_kwh, meter.energy_exported_kwh),
            None => (None, None),
        };
        let sample = Sample {
            at: snapshot.at,
            pv_w,
            ac_w,
            house_w,
            import_w,
            export_w,
            energy_imported_kwh,
            energy_exported_kwh,
            limit_w,
        };
        let sample_date = sample.at.date_naive();

        if sample_date != self.today_date {
            let was_viewing_today = self.history_date == self.today_date;
            self.today_date = sample_date;
            match self.load_history_from_db(sample_date) {
                Ok(samples) => {
                    self.today_history = History::from_samples(HISTORY_CAPACITY, samples);
                }
                Err(error) => {
                    self.today_history = History::new(HISTORY_CAPACITY);
                    self.add_event(
                        Level::Warn,
                        format!("No se pudo cargar el histórico de hoy: {error}"),
                    );
                }
            }
            if was_viewing_today {
                self.history_date = sample_date;
                self.history = self.today_history.clone();
            }
        }

        if self
            .today_history
            .latest()
            .is_none_or(|latest| latest.at != sample.at)
        {
            self.today_history.push(sample.clone());
        }
        if self.history_date == sample_date
            && self
                .history
                .latest()
                .is_none_or(|latest| latest.at != sample.at)
        {
            self.history.push(sample);
        }
    }

    fn load_history_from_db(&self, date: NaiveDate) -> anyhow::Result<Vec<Sample>> {
        let dir = self.config.log_dir()?;
        logging::load_history_for_day(&dir, date)
    }

    fn move_history_day(&mut self, days: i64) {
        let Some(date) = self
            .history_date
            .checked_add_signed(chrono::Duration::days(days))
        else {
            return;
        };
        if date > self.today_date || date == self.history_date {
            return;
        }

        if date == self.today_date {
            self.history = self.today_history.clone();
        } else {
            match self.load_history_from_db(date) {
                Ok(samples) => {
                    self.history = History::from_samples(HISTORY_CAPACITY, samples);
                }
                Err(error) => {
                    self.add_event(
                        Level::Warn,
                        format!("No se pudo cargar el histórico de {date}: {error}"),
                    );
                    return;
                }
            }
        }
        self.history_date = date;
    }

    pub fn handle_key(&mut self, key: KeyEvent, tx: &mpsc::Sender<PollerCommand>) {
        debug!(
            code = ?key.code,
            screen = self.screen.title(),
            modal = self
                .modal
                .as_ref()
                .map(modal_name)
                .unwrap_or("ninguno"),
            "tecla recibida"
        );
        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('c')) {
            self.should_quit = true;
            return;
        }

        if self.modal.is_some() {
            self.handle_modal_key(key, tx);
            return;
        }

        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Char('?') => self.screen = Screen::Help,
            KeyCode::Tab => self.screen = self.screen.next(),
            KeyCode::BackTab => self.screen = self.screen.previous(),
            KeyCode::Left if self.screen == Screen::History => self.move_history_day(-1),
            KeyCode::Right if self.screen == Screen::History => self.move_history_day(1),
            KeyCode::Left => self.screen = self.screen.previous(),
            KeyCode::Right => self.screen = self.screen.next(),
            KeyCode::Char(character) => {
                if let Some(screen) = Screen::from_shortcut(character) {
                    self.screen = screen;
                } else if self.screen == Screen::Control {
                    self.handle_control_key(key, tx);
                }
            }
            KeyCode::F(2) => self.toggle_write_mode(),
            KeyCode::F(5) => {
                let _ = tx.try_send(PollerCommand::Poll);
                self.add_event(Level::Info, "Lectura solicitada manualmente");
            }
            _ => {}
        }
    }

    fn handle_control_key(&mut self, key: KeyEvent, tx: &mpsc::Sender<PollerCommand>) {
        match key.code {
            KeyCode::Char('w') => {
                self.modal = Some(Modal::Prompt(Prompt::new(PromptKind::Watts)));
            }
            KeyCode::Char('p') => {
                self.modal = Some(Modal::Prompt(Prompt::new(PromptKind::Percent)));
            }
            KeyCode::Char('z') => self.prepare_command(ExportCommand::Zero),
            KeyCode::Char('u') => self.prepare_command(ExportCommand::Unlimited),
            _ => {
                let _ = tx;
            }
        }
    }

    fn toggle_write_mode(&mut self) {
        if self.config.control.read_only {
            self.message(
                Level::Warn,
                "Solo lectura",
                "La configuración tiene control.read_only = true. Cambia ese valor \
                 a false y reinicia la aplicación para poder escribir en el inversor.",
            );
            return;
        }
        self.write_armed = !self.write_armed;
        if self.write_armed {
            self.add_event(
                Level::Warn,
                "Modo escritura activado. Cada comando pedirá confirmación.",
            );
        } else {
            self.add_event(Level::Info, "Modo escritura desactivado.");
        }
    }

    fn message(&mut self, level: Level, title: impl Into<String>, body: impl Into<String>) {
        self.modal = Some(Modal::Message {
            title: title.into(),
            body: body.into(),
            level,
        });
    }

    /// Preflight común a toda escritura. Si algo falla, no se abre el modal
    /// de confirmación y no se envía nada.
    pub fn prepare_command(&mut self, command: ExportCommand) {
        if self.config.control.read_only {
            self.message(
                Level::Warn,
                "Solo lectura",
                "La configuración impide escribir (control.read_only = true).",
            );
            return;
        }
        if !self.write_armed {
            self.message(
                Level::Warn,
                "Modo escritura desactivado",
                "Pulsa F2 para activar el modo escritura. Después podrás revisar y \
                 confirmar el comando.",
            );
            return;
        }
        if self.sending.is_some() {
            self.message(
                Level::Warn,
                "Comando en curso",
                "Espera a que termine el comando actual antes de preparar otro.",
            );
            return;
        }
        let Some(snapshot) = self.snapshot.as_ref() else {
            self.message(
                Level::Warn,
                "Sin datos recientes",
                "Todavía no hay una lectura del inversor. Espera a que la conexión \
                 se establezca o pulsa F5 para forzar una lectura.",
            );
            return;
        };
        let Some(export) = snapshot.export.as_ref() else {
            self.message(
                Level::Warn,
                "Registros no disponibles",
                "El inversor no expone los registros de límite de exportación. \
                 No se enviará nada.",
            );
            return;
        };

        let pmax = snapshot.info.pmax_or_default();
        if let Err(error) = command.validate(pmax, self.config.control.max_power_margin) {
            self.message(Level::Error, "Validación de seguridad fallida", error);
            return;
        }

        self.modal = Some(Modal::Confirm(Confirm::new(command, export.clone())));
    }

    fn dispatch(&mut self, command: ExportCommand, tx: &mpsc::Sender<PollerCommand>) {
        match tx.try_send(PollerCommand::Execute(command.clone())) {
            Ok(()) => {
                self.modal = None;
                self.sending = Some("Enviando comando…".to_string());
                self.add_event(Level::Warn, format!("Enviando: {}", command.label()));
            }
            Err(_) => {
                self.message(
                    Level::Error,
                    "No se pudo enviar",
                    "El canal de comandos está ocupado. Inténtalo de nuevo en unos segundos.",
                );
            }
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent, tx: &mpsc::Sender<PollerCommand>) {
        let Some(modal) = self.modal.take() else {
            return;
        };

        debug!(code = ?key.code, modal = modal_name(&modal), "tecla dentro de modal");

        match modal {
            Modal::Prompt(mut prompt) => match key.code {
                KeyCode::Esc => {
                    self.add_event(Level::Info, "Entrada cancelada por el usuario");
                }
                KeyCode::Enter => match prompt.build() {
                    Ok(command) => self.prepare_command(command),
                    Err(error) => {
                        prompt.error = Some(error);
                        self.modal = Some(Modal::Prompt(prompt));
                    }
                },
                KeyCode::Backspace => {
                    prompt.input.pop();
                    prompt.error = None;
                    self.modal = Some(Modal::Prompt(prompt));
                }
                KeyCode::Char(character) => {
                    if (character.is_ascii_digit() || character == '.' || character == ',')
                        && prompt.input.len() < 9
                    {
                        prompt
                            .input
                            .push(if character == ',' { '.' } else { character });
                        prompt.error = None;
                    }
                    self.modal = Some(Modal::Prompt(prompt));
                }
                _ => self.modal = Some(Modal::Prompt(prompt)),
            },

            Modal::Confirm(mut confirm) => match key.code {
                KeyCode::Esc => {
                    self.add_event(Level::Info, "Comando cancelado por el usuario");
                }
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => {
                    confirm.send_focus = !confirm.send_focus;
                    self.modal = Some(Modal::Confirm(confirm));
                }
                KeyCode::Enter => {
                    if confirm.send_focus {
                        if confirm.command.requires_typed_confirmation() {
                            self.modal = Some(Modal::Typed(Typed {
                                confirm,
                                input: String::new(),
                                error: None,
                            }));
                        } else {
                            self.dispatch(confirm.command.clone(), tx);
                        }
                    } else {
                        self.add_event(Level::Info, "Comando cancelado por el usuario");
                    }
                }
                _ => self.modal = Some(Modal::Confirm(confirm)),
            },

            Modal::Typed(mut typed) => match key.code {
                KeyCode::Esc => self.modal = Some(Modal::Confirm(typed.confirm)),
                KeyCode::Enter => {
                    if typed.input == "ENVIAR" {
                        self.dispatch(typed.confirm.command.clone(), tx);
                    } else {
                        typed.error =
                            Some("Escribe ENVIAR en mayúsculas para confirmar".to_string());
                        self.modal = Some(Modal::Typed(typed));
                    }
                }
                KeyCode::Backspace => {
                    typed.input.pop();
                    typed.error = None;
                    self.modal = Some(Modal::Typed(typed));
                }
                KeyCode::Char(character) => {
                    if character.is_ascii_alphabetic() && typed.input.len() < 6 {
                        typed.input.push(character.to_ascii_uppercase());
                        typed.error = None;
                    }
                    self.modal = Some(Modal::Typed(typed));
                }
                _ => self.modal = Some(Modal::Typed(typed)),
            },

            Modal::Result(outcome) => {
                let close = matches!(key.code, KeyCode::Enter | KeyCode::Esc | KeyCode::Char(' '));
                if !close {
                    self.modal = Some(Modal::Result(outcome));
                }
            }

            Modal::Message { title, body, level } => {
                let close = matches!(key.code, KeyCode::Enter | KeyCode::Esc | KeyCode::Char(' '));
                if !close {
                    self.modal = Some(Modal::Message { title, body, level });
                }
            }
        }
    }
}

fn modal_name(modal: &Modal) -> &'static str {
    match modal {
        Modal::Prompt(_) => "prompt",
        Modal::Confirm(_) => "confirm",
        Modal::Typed(_) => "typed",
        Modal::Result(_) => "result",
        Modal::Message { .. } => "message",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::huawei::{DeviceInfo, ExportState, Snapshot};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn app_with_snapshot(read_only: bool) -> App {
        let mut config = Config::default();
        config.control.read_only = read_only;
        let mut app = App::new(config);
        let snapshot = Snapshot {
            info: DeviceInfo {
                model: "SUN2000-5KTL-L1".to_string(),
                serial: "HV2140000001".to_string(),
                pmax_w: Some(5_000),
                ..DeviceInfo::default()
            },
            export: Some(ExportState {
                mode: 0,
                limit_w: 0,
                limit_pct: 0.0,
            }),
            ..Snapshot::default()
        };
        app.snapshot = Some(snapshot);
        app.connection = ConnectionState::Online;
        app.screen = Screen::Control;
        app
    }

    fn send_key(app: &mut App, tx: &mpsc::Sender<PollerCommand>, code: KeyCode) {
        app.handle_key(key(code), tx);
    }

    #[test]
    fn history_arrows_navigate_days_without_leaving_the_screen() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.logging.dir = dir.path().to_string_lossy().into_owned();
        let mut app = App::new(config);
        let (tx, _rx) = mpsc::channel(4);
        let today = Local::now().date_naive();
        app.screen = Screen::History;

        assert_eq!(app.history_date, today);
        send_key(&mut app, &tx, KeyCode::Left);
        assert_eq!(app.history_date, today.pred_opt().unwrap());
        assert_eq!(app.screen, Screen::History);

        send_key(&mut app, &tx, KeyCode::Right);
        assert_eq!(app.history_date, today);
        send_key(&mut app, &tx, KeyCode::Right);
        assert_eq!(app.history_date, today);
        assert_eq!(app.screen, Screen::History);
    }

    #[test]
    fn default_focus_is_cancel_and_enter_writes_nothing() {
        let mut app = app_with_snapshot(false);
        let (tx, mut rx) = mpsc::channel(4);
        app.write_armed = true;

        send_key(&mut app, &tx, KeyCode::Char('z'));
        assert!(matches!(app.modal, Some(Modal::Confirm(_))));
        if let Some(Modal::Confirm(confirm)) = &app.modal {
            assert!(!confirm.send_focus, "el foco inicial debe ser Cancelar");
        }

        send_key(&mut app, &tx, KeyCode::Enter);
        assert!(app.modal.is_none());
        assert!(
            rx.try_recv().is_err(),
            "cancelar no debe enviar ningún comando"
        );
    }

    #[test]
    fn write_mode_requires_f2_before_preparing_a_command() {
        let mut app = app_with_snapshot(false);
        let (tx, _rx) = mpsc::channel(4);

        send_key(&mut app, &tx, KeyCode::Char('z'));
        assert!(matches!(app.modal, Some(Modal::Message { .. })));

        send_key(&mut app, &tx, KeyCode::Esc);
        send_key(&mut app, &tx, KeyCode::F(2));
        assert!(app.write_armed);

        send_key(&mut app, &tx, KeyCode::Char('z'));
        assert!(matches!(app.modal, Some(Modal::Confirm(_))));
    }

    #[test]
    fn read_only_config_never_arms_write_mode() {
        let mut app = app_with_snapshot(true);
        let (tx, _rx) = mpsc::channel(4);

        send_key(&mut app, &tx, KeyCode::F(2));
        assert!(!app.write_armed);
        assert!(matches!(app.modal, Some(Modal::Message { .. })));

        send_key(&mut app, &tx, KeyCode::Esc);
        send_key(&mut app, &tx, KeyCode::Char('z'));
        assert!(matches!(app.modal, Some(Modal::Message { .. })));
    }

    #[test]
    fn zero_export_requires_typed_send_and_dispatches() {
        let mut app = app_with_snapshot(false);
        let (tx, mut rx) = mpsc::channel(4);
        app.write_armed = true;

        send_key(&mut app, &tx, KeyCode::Char('z'));
        send_key(&mut app, &tx, KeyCode::Right);
        send_key(&mut app, &tx, KeyCode::Enter);
        assert!(matches!(app.modal, Some(Modal::Typed(_))));

        for character in "ENVIAR".chars() {
            send_key(&mut app, &tx, KeyCode::Char(character));
        }
        send_key(&mut app, &tx, KeyCode::Enter);

        match rx.try_recv() {
            Ok(PollerCommand::Execute(ExportCommand::Zero)) => {}
            other => panic!("se esperaba Execute(Zero), llegó {other:?}"),
        }
        assert!(app.sending.is_some());
    }

    #[test]
    fn typed_confirmation_rejects_wrong_word() {
        let mut app = app_with_snapshot(false);
        let (tx, mut rx) = mpsc::channel(4);
        app.write_armed = true;

        send_key(&mut app, &tx, KeyCode::Char('u'));
        send_key(&mut app, &tx, KeyCode::Right);
        send_key(&mut app, &tx, KeyCode::Enter);
        for character in "ENVI".chars() {
            send_key(&mut app, &tx, KeyCode::Char(character));
        }
        send_key(&mut app, &tx, KeyCode::Enter);

        assert!(matches!(app.modal, Some(Modal::Typed(_))));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn watts_flow_dispatches_without_typed_word() {
        let mut app = app_with_snapshot(false);
        let (tx, mut rx) = mpsc::channel(4);
        app.write_armed = true;

        send_key(&mut app, &tx, KeyCode::Char('w'));
        assert!(matches!(app.modal, Some(Modal::Prompt(_))));
        for character in "3000".chars() {
            send_key(&mut app, &tx, KeyCode::Char(character));
        }
        send_key(&mut app, &tx, KeyCode::Enter);
        assert!(matches!(app.modal, Some(Modal::Confirm(_))));

        send_key(&mut app, &tx, KeyCode::Right);
        send_key(&mut app, &tx, KeyCode::Enter);

        match rx.try_recv() {
            Ok(PollerCommand::Execute(ExportCommand::SetWatts(3_000))) => {}
            other => panic!("se esperaba Execute(SetWatts(3000)), llegó {other:?}"),
        }
    }

    #[test]
    fn command_above_pmax_is_rejected_before_confirmation() {
        let mut app = app_with_snapshot(false);
        let (tx, mut rx) = mpsc::channel(4);
        app.write_armed = true;

        send_key(&mut app, &tx, KeyCode::Char('w'));
        for character in "9000".chars() {
            send_key(&mut app, &tx, KeyCode::Char(character));
        }
        send_key(&mut app, &tx, KeyCode::Enter);

        assert!(matches!(app.modal, Some(Modal::Message { .. })));
        assert!(rx.try_recv().is_err());
    }
}
