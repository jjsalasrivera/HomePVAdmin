pub mod render;

use std::io;

use crossterm::event::{Event, KeyEvent, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::mpsc;

use crate::app::App;
use crate::config::Config;
use crate::poller::{AppEvent, PollerCommand};

pub async fn run(config: Config, write: bool) -> anyhow::Result<()> {
    let mut app = App::new(config.clone());
    app.write_armed = write && !config.control.read_only;
    if write && config.control.read_only {
        app.add_event(
            crate::app::Level::Warn,
            "Se pidió modo escritura, pero control.read_only = true lo impide.",
        );
    }

    // Precarga el histórico de hoy para que la gráfica muestre el día completo.
    if let Ok(dir) = config.log_dir() {
        match crate::logging::load_history_for_day(&dir, app.history_date) {
            Ok(samples) if !samples.is_empty() => {
                let n = samples.len();
                app.set_today_history(samples);
                app.add_event(
                    crate::app::Level::Info,
                    format!("Histórico del día precargado ({n} muestras)."),
                );
            }
            Ok(samples) => app.set_today_history(samples),
            Err(error) => {
                app.add_event(
                    crate::app::Level::Warn,
                    format!("No se pudo precargar el histórico de hoy: {error}"),
                );
            }
        }
    }

    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<AppEvent>();
    let (command_tx, command_rx) = mpsc::channel::<PollerCommand>(16);
    let poller = tokio::spawn(crate::poller::run(config, event_tx, command_rx));

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let (key_tx, mut key_rx) = mpsc::unbounded_channel::<KeyEvent>();
    std::thread::spawn(move || {
        loop {
            match crossterm::event::read() {
                Ok(Event::Key(key)) => {
                    if key.kind != KeyEventKind::Release && key_tx.send(key).is_err() {
                        break;
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    });

    let mut ticker = tokio::time::interval(std::time::Duration::from_millis(1_000));
    let mut sigint = Box::pin(tokio::signal::ctrl_c());

    let result = loop {
        if let Err(error) = terminal.draw(|frame| render::draw(frame, &app)) {
            break Err(error.into());
        }

        tokio::select! {
            Some(key) = key_rx.recv() => {
                app.handle_key(key, &command_tx);
                if app.should_quit {
                    break Ok(());
                }
            }
            Some(event) = event_rx.recv() => app.handle_event(event),
            _ = ticker.tick() => {}
            _ = &mut sigint => break Ok(()),
        }
    };

    let _ = command_tx.send(PollerCommand::Shutdown).await;
    let _ = tokio::time::timeout(std::time::Duration::from_secs(3), poller).await;

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    result
}
