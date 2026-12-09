use chrono::Local;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Axis, Block, Borders, Cell, Chart, Clear, Dataset, GraphType, LegendPosition, Paragraph, Row,
    Table, Wrap,
};

use crate::app::{
    App, Confirm, ConnectionState, EventLine, Level, Modal, Prompt, Screen, Session, Typed,
};
use crate::history::History;
use crate::huawei::{ExportCommand, Snapshot};

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let layout = Layout::vertical([
        Constraint::Length(4),
        Constraint::Min(6),
        Constraint::Length(2),
    ])
    .split(area);

    header(frame, layout[0], app);
    match app.screen {
        Screen::Dashboard => dashboard(frame, layout[1], app),
        Screen::Pv => pv_screen(frame, layout[1], app),
        Screen::History => history_screen(frame, layout[1], app),
        Screen::Control => control_screen(frame, layout[1], app),
        Screen::Diagnostics => diagnostics_screen(frame, layout[1], app),
        Screen::Help => help_screen(frame, layout[1], app),
    }
    footer(frame, layout[2], app);

    if let Some(modal) = &app.modal {
        modal_overlay(frame, area, modal, app);
    }
}

fn header(frame: &mut Frame, area: Rect, app: &App) {
    let title = Span::styled(
        format!(" {} {} ", crate::APP_NAME, crate::APP_VERSION),
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    );

    let mode = if app.config.control.read_only {
        Span::styled(
            " SOLO LECTURA ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    } else if app.write_armed {
        Span::styled(
            " MODO ESCRITURA ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            " ESCRITURA DESACTIVADA ",
            Style::default().fg(Color::Black).bg(Color::DarkGray),
        )
    };

    let mut first = vec![title, Span::raw(" "), mode];
    if let Some(sending) = &app.sending {
        first.push(Span::raw("  "));
        first.push(Span::styled(
            format!("⏳ {sending}"),
            Style::default().fg(Color::Yellow),
        ));
    }

    let (dot, state_text, color) = match app.connection {
        ConnectionState::Online => ("●", "ONLINE", Color::Green),
        ConnectionState::Connecting => ("●", "CONECTANDO", Color::Yellow),
        ConnectionState::Offline => ("●", "SIN CONEXIÓN", Color::Red),
    };
    let device = app
        .snapshot
        .as_ref()
        .map(|snapshot| {
            format!(
                "{} · SN {}",
                snapshot.info.display_name(),
                snapshot.info.serial
            )
        })
        .unwrap_or_else(|| "sin datos del inversor".to_string());
    let updated = app
        .updated_at
        .map(|at| at.format("%H:%M:%S").to_string())
        .unwrap_or_else(|| "—".to_string());

    let second = vec![
        Span::styled(
            format!("{dot} {state_text}"),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ),
        Span::raw("   "),
        Span::raw(device),
        Span::raw("   "),
        Span::styled(
            format!("actualizado {updated}"),
            Style::default().fg(Color::DarkGray),
        ),
    ];

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    frame.render_widget(
        Paragraph::new(vec![Line::from(first), Line::from(second)]).block(block),
        area,
    );
}

fn footer(frame: &mut Frame, area: Rect, app: &App) {
    let keys = match app.screen {
        Screen::History => {
            "q salir · ← día anterior · → día siguiente (hasta hoy) · Tab pantallas · F5 leer · ? ayuda"
        }
        Screen::Control => {
            "q salir · 1-6 pantallas · Tab cambiar · F2 escritura · F5 leer · w vatios · p % · z cero · u sin límite · ? ayuda"
        }
        _ => "q salir · 1-6 pantallas · Tab cambiar · F2 modo escritura · F5 leer ahora · ? ayuda",
    };

    let mut lines = vec![Line::from(Span::styled(
        keys,
        Style::default().fg(Color::DarkGray),
    ))];

    if let Some(error) = &app.last_error {
        lines.push(Line::from(Span::styled(
            format!("Último error: {error}"),
            Style::default().fg(Color::Red),
        )));
    } else if let Some(sending) = &app.sending {
        lines.push(Line::from(Span::styled(
            format!("Comando en curso: {sending}"),
            Style::default().fg(Color::Yellow),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "Lectura segura por defecto: escribir siempre exige confirmación explícita.",
            Style::default().fg(Color::DarkGray),
        )));
    }

    frame.render_widget(Paragraph::new(lines), area);
}

fn panel(title: impl Into<String>) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .title(Line::from(Span::styled(
            title.into(),
            Style::default()
                .fg(Color::Gray)
                .add_modifier(Modifier::BOLD),
        )))
        .border_style(Style::default().fg(Color::DarkGray))
}

fn dashboard(frame: &mut Frame, area: Rect, app: &App) {
    let layout = Layout::vertical([
        Constraint::Length(5),
        Constraint::Min(7),
        Constraint::Length(8),
    ])
    .split(area);

    let metrics = Layout::horizontal([
        Constraint::Ratio(1, 4),
        Constraint::Ratio(1, 4),
        Constraint::Ratio(1, 4),
        Constraint::Ratio(1, 4),
    ])
    .split(layout[0]);

    let snapshot = app.snapshot.as_ref();
    let pv_kw = snapshot.and_then(|snapshot| snapshot.live.input_power_kw());
    let ac_kw = snapshot.and_then(|snapshot| snapshot.live.active_power_kw());
    let house_kw = snapshot
        .and_then(Snapshot::house_power_w)
        .map(|watts| watts / 1_000.0);
    let has_meter = snapshot.and_then(Snapshot::net_meter_power_w).is_some();

    metric(
        frame,
        metrics[0],
        "Potencia PV",
        pv_kw
            .map(|value| format!("{value:.2} kW"))
            .unwrap_or_else(|| "—".into()),
        snapshot
            .map(|snapshot| format!("{} strings", snapshot.live.pv.len()))
            .unwrap_or_else(|| "sin datos".into()),
        Color::Cyan,
    );

    metric(
        frame,
        metrics[1],
        "Potencia AC",
        ac_kw
            .map(|value| format!("{value:.2} kW"))
            .unwrap_or_else(|| "—".into()),
        snapshot
            .and_then(|snapshot| snapshot.live.grid_frequency_hz)
            .map(|frequency| format!("{frequency:.2} Hz"))
            .unwrap_or_else(|| "sin datos".into()),
        Color::Green,
    );

    metric(
        frame,
        metrics[2],
        "Consumo casa",
        house_kw
            .map(|value| format!("{value:.2} kW"))
            .unwrap_or_else(|| "—".into()),
        if has_meter {
            "calculado: AC − red"
        } else {
            "estimado sin medidor"
        }
        .into(),
        Color::Magenta,
    );

    let (grid_power, grid_status) = match snapshot.and_then(|snapshot| snapshot.meter.as_ref()) {
        Some(meter) if meter.status == Some(0) => ("—".to_string(), "medidor sin conexión"),
        Some(meter) => match meter.active_power_w {
            Some(power) if power < 0 => (
                format!("{:.2} kW", power.unsigned_abs() as f64 / 1_000.0),
                "importando de la red",
            ),
            Some(power) if power > 0 => (
                format!("{:.2} kW", power as f64 / 1_000.0),
                "exportando a la red",
            ),
            Some(_) => ("0.00 kW".to_string(), "balance neto"),
            None => ("—".to_string(), "sin lectura de potencia"),
        },
        None => ("—".to_string(), "medidor no disponible"),
    };

    metric(
        frame,
        metrics[3],
        "Potencia de red",
        grid_power,
        grid_status.to_string(),
        Color::Yellow,
    );

    let middle = Layout::horizontal([Constraint::Percentage(52), Constraint::Percentage(48)])
        .split(layout[1]);
    status_panel(frame, middle[0], app);
    energy_panel(frame, middle[1], app);
    events_panel(frame, layout[2], app, "Eventos recientes", 8);
}

fn metric(frame: &mut Frame, area: Rect, title: &str, value: String, detail: String, color: Color) {
    let text = Text::from(vec![
        Line::from(Span::styled(
            value,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            detail,
            Style::default()
                .fg(Color::Gray)
                .add_modifier(Modifier::BOLD),
        )),
    ]);
    frame.render_widget(
        Paragraph::new(text)
            .block(panel(title.to_string()))
            .alignment(Alignment::Center),
        area,
    );
}

fn status_panel(frame: &mut Frame, area: Rect, app: &App) {
    let block = panel("Estado y medidas");
    let mut lines = Vec::new();

    if let Some(snapshot) = app.snapshot.as_ref() {
        let live = &snapshot.live;
        let status_color = match live.device_status {
            Some(0x0200..=0x0203) => Color::Green,
            Some(0x0300..=0x0308) => Color::Red,
            Some(_) => Color::Yellow,
            None => Color::Gray,
        };

        lines.push(kv(
            "Estado",
            Span::styled(
                live.status_name().to_string(),
                Style::default().fg(status_color),
            ),
        ));
        lines.push(kv(
            "Frecuencia",
            Span::raw(fmt_opt(live.grid_frequency_hz, "Hz", 2)),
        ));
        lines.push(kv(
            "Temperatura",
            Span::raw(fmt_opt(live.internal_temp_c, "°C", 1)),
        ));
        lines.push(kv(
            "Eficiencia",
            Span::raw(fmt_opt(live.efficiency_pct, "%", 2)),
        ));
        lines.push(kv(
            "Aislamiento",
            Span::raw(fmt_opt(live.insulation_mohm, "MΩ", 2)),
        ));
        lines.push(kv(
            "Alarmas",
            if live.has_alarms() {
                Span::styled(live.alarm_hex(), Style::default().fg(Color::Red))
            } else {
                Span::styled("ninguna", Style::default().fg(Color::Green))
            },
        ));
        lines.push(kv(
            "Strings PV",
            Span::raw(format!(
                "{} activos de {}",
                live.pv.len(),
                snapshot.info.nb_pv_strings.unwrap_or(0)
            )),
        ));
    } else {
        lines.push(Line::from(Span::styled(
            "Esperando la primera lectura del inversor…",
            Style::default().fg(Color::Gray),
        )));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn energy_panel(frame: &mut Frame, area: Rect, app: &App) {
    let block = panel("Energía");
    let mut lines = Vec::new();

    if let Some(snapshot) = app.snapshot.as_ref() {
        let live = &snapshot.live;
        lines.push(kv(
            "Hoy (producción)",
            Span::raw(fmt_opt(live.energy_daily_kwh, "kWh", 2)),
        ));
        let meter = snapshot.meter.as_ref();
        let imported_today = app.today_history.energy_imported_delta_kwh().or_else(|| {
            // Sin histórico local: no inventamos. El contador total se muestra abajo.
            None
        });
        lines.push(kv(
            "Hoy (consumida de red)",
            Span::raw(fmt_opt(imported_today, "kWh", 2)),
        ));
        let exported_today = app.today_history.energy_exported_delta_kwh();
        lines.push(kv(
            "Hoy (exportada a red)",
            Span::raw(fmt_opt(exported_today, "kWh", 2)),
        ));
        lines.push(kv(
            "Este mes",
            Span::raw(fmt_opt(live.energy_monthly_kwh, "kWh", 2)),
        ));
        lines.push(kv(
            "Este año",
            Span::raw(fmt_opt(live.energy_yearly_kwh, "kWh", 2)),
        ));
        lines.push(kv(
            "Total producción",
            Span::raw(fmt_opt(live.energy_total_kwh, "kWh", 2)),
        ));
        lines.push(kv(
            "Total importada red",
            Span::raw(fmt_opt(
                meter.and_then(|meter| meter.energy_imported_kwh),
                "kWh",
                2,
            )),
        ));
        lines.push(kv(
            "Total exportada red",
            Span::raw(fmt_opt(
                meter.and_then(|meter| meter.energy_exported_kwh),
                "kWh",
                2,
            )),
        ));
    } else {
        lines.push(Line::from(Span::styled(
            "Sin datos de energía todavía.",
            Style::default().fg(Color::Gray),
        )));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn events_panel(frame: &mut Frame, area: Rect, app: &App, title: &str, maximum: usize) {
    let block = panel(title.to_string());
    let visible = (area.height.saturating_sub(2) as usize).min(maximum).max(1);
    let lines: Vec<Line> = app
        .events
        .iter()
        .rev()
        .take(visible)
        .rev()
        .map(event_line)
        .collect();

    let lines = if lines.is_empty() {
        vec![Line::from(Span::styled(
            "Sin eventos.",
            Style::default().fg(Color::Gray),
        ))]
    } else {
        lines
    };

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn event_line(event: &EventLine) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            event.at.format("%H:%M:%S").to_string(),
            Style::default().fg(Color::DarkGray),
        ),
        Span::raw(" "),
        Span::styled(
            format!("[{}]", level_name(event.level)),
            Style::default().fg(level_color(event.level)),
        ),
        Span::raw(" "),
        Span::styled(event.text.clone(), Style::default().fg(Color::Gray)),
    ])
}

fn pv_screen(frame: &mut Frame, area: Rect, app: &App) {
    let layout = Layout::vertical([Constraint::Min(6), Constraint::Min(7)]).split(area);

    let pv_block = panel("Strings fotovoltaicos");
    let inner_width = pv_block.inner(layout[0]).width;
    let _ = inner_width;

    let mut rows = Vec::new();
    if let Some(snapshot) = app.snapshot.as_ref() {
        for string in &snapshot.live.pv {
            rows.push(Row::new(vec![
                Cell::from(format!("#{}", string.index)),
                Cell::from(fmt_opt(string.voltage_v, "V", 1)),
                Cell::from(fmt_opt(string.current_a, "A", 2)),
                Cell::from(fmt_opt(string.power_w.map(|w| w / 1000.0), "kW", 2)),
            ]));
        }
    }

    if rows.is_empty() {
        frame.render_widget(
            Paragraph::new("Sin datos de strings PV disponibles.")
                .block(pv_block)
                .style(Style::default().fg(Color::Gray)),
            layout[0],
        );
    } else {
        let table = Table::new(
            rows,
            [
                Constraint::Length(10),
                Constraint::Length(14),
                Constraint::Length(14),
                Constraint::Length(14),
            ],
        )
        .header(
            Row::new(vec!["String", "Tensión", "Corriente", "Potencia"])
                .style(Style::default().add_modifier(Modifier::BOLD)),
        )
        .block(pv_block);
        frame.render_widget(table, layout[0]);
    }

    let columns = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(layout[1]);
    ac_panel(frame, columns[0], app);
    totals_panel(frame, columns[1], app);
}

fn ac_panel(frame: &mut Frame, area: Rect, app: &App) {
    let block = panel("Lado de red (AC)");
    let mut lines = Vec::new();

    if let Some(snapshot) = app.snapshot.as_ref() {
        let live = &snapshot.live;
        lines.push(kv(
            "Línea AB",
            Span::raw(fmt_opt(live.line_voltage_ab_v, "V", 1)),
        ));
        lines.push(kv(
            "Línea BC",
            Span::raw(fmt_opt(live.line_voltage_bc_v, "V", 1)),
        ));
        lines.push(kv(
            "Línea CA",
            Span::raw(fmt_opt(live.line_voltage_ca_v, "V", 1)),
        ));
        lines.push(Line::raw(""));
        lines.push(kv(
            "Fase A",
            Span::raw(format!(
                "{} · {}",
                fmt_opt(live.phase_voltage_a_v, "V", 1),
                fmt_opt(live.phase_current_a_a, "A", 2)
            )),
        ));
        lines.push(kv(
            "Fase B",
            Span::raw(format!(
                "{} · {}",
                fmt_opt(live.phase_voltage_b_v, "V", 1),
                fmt_opt(live.phase_current_b_a, "A", 2)
            )),
        ));
        lines.push(kv(
            "Fase C",
            Span::raw(format!(
                "{} · {}",
                fmt_opt(live.phase_voltage_c_v, "V", 1),
                fmt_opt(live.phase_current_c_a, "A", 2)
            )),
        ));
    } else {
        lines.push(Line::from(Span::styled(
            "Sin datos AC.",
            Style::default().fg(Color::Gray),
        )));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn totals_panel(frame: &mut Frame, area: Rect, app: &App) {
    let block = panel("Resumen instantáneo");
    let mut lines = Vec::new();

    if let Some(snapshot) = app.snapshot.as_ref() {
        let live = &snapshot.live;
        lines.push(kv(
            "Potencia PV",
            Span::raw(fmt_opt(live.input_power_kw(), "kW", 2)),
        ));
        lines.push(kv(
            "Potencia AC",
            Span::raw(fmt_opt(live.active_power_kw(), "kW", 2)),
        ));
        lines.push(kv(
            "Pico hoy",
            Span::raw(fmt_opt(
                live.day_peak_power_w.map(|value| value as f64 / 1_000.0),
                "kW",
                2,
            )),
        ));
        lines.push(kv(
            "Reactiva",
            Span::raw(fmt_opt(live.reactive_power_var.map(|v| v as f64), "var", 0)),
        ));
        lines.push(kv(
            "Frecuencia",
            Span::raw(fmt_opt(live.grid_frequency_hz, "Hz", 2)),
        ));
        lines.push(kv(
            "Temperatura",
            Span::raw(fmt_opt(live.internal_temp_c, "°C", 1)),
        ));
        lines.push(kv(
            "Código de fallo",
            Span::raw(match live.fault_code {
                Some(0) | None => "ninguno".to_string(),
                Some(code) => format!("0x{code:04X}"),
            }),
        ));
    } else {
        lines.push(Line::from(Span::styled(
            "Sin datos.",
            Style::default().fg(Color::Gray),
        )));
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn history_screen(frame: &mut Frame, area: Rect, app: &App) {
    let layout = Layout::vertical([Constraint::Length(3), Constraint::Min(6)]).split(area);
    history_summary(frame, layout[0], app);
    flow_chart(frame, layout[1], app);
}

fn history_summary(frame: &mut Frame, area: Rect, app: &App) {
    let mut spans = Vec::new();
    let title = app
        .history
        .latest()
        .map(|sample| format!("Última muestra · {}", sample.at.format("%H:%M")))
        .unwrap_or_else(|| "Resumen del día".to_string());
    if let Some(sample) = app.history.latest() {
        push_metric(&mut spans, "Producción AC", sample.ac_w, Color::Green);
        spans.push(Span::raw("     "));
        push_metric(&mut spans, "Consumo casa", sample.house_w, Color::Magenta);
        spans.push(Span::raw("     "));
        push_metric(&mut spans, "Exportado a red", sample.export_w, Color::Cyan);
        if let Some(imported_kwh) = app.history.energy_imported_delta_kwh() {
            spans.push(Span::raw("     "));
            spans.push(Span::styled(
                "Consumida de red: ",
                Style::default()
                    .fg(Color::Gray)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                format!("{imported_kwh:.2} kWh"),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        let has_meter = app
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.meter.as_ref())
            .is_some_and(|meter| meter.status != Some(0));
        if app.history_date == Local::now().date_naive() && !has_meter {
            spans.push(Span::styled(
                "   · sin medidor de red (consumo estimado)",
                Style::default().fg(Color::DarkGray),
            ));
        }
    } else {
        spans.push(Span::styled(
            "Sin datos todavía…",
            Style::default().fg(Color::Gray),
        ));
    }

    frame.render_widget(
        Paragraph::new(Line::from(spans))
            .block(panel(title))
            .alignment(Alignment::Center),
        area,
    );
}

type Series = Vec<(f64, f64)>;

/// Series del histórico ya convertidas a kW, que es la unidad del eje Y.
///
/// Muestra producción AC, consumo de la vivienda y exportación a red. La
/// importación no se pinta como línea aparte: se ve cuando el consumo supera a
/// la producción AC (`consumo - producción`).
fn flow_series_for_day(
    history: &History,
    date: chrono::NaiveDate,
    width: usize,
) -> (Series, Series, Series) {
    fn in_kw<F>(history: &History, date: chrono::NaiveDate, width: usize, extract: F) -> Series
    where
        F: Fn(&crate::history::Sample) -> f64,
    {
        history
            .series_for_day(date, width, extract)
            .into_iter()
            .map(|(minute, watts)| (minute, watts / 1_000.0))
            .collect()
    }

    (
        in_kw(history, date, width, |sample: &crate::history::Sample| {
            sample.ac_w
        }),
        in_kw(history, date, width, |sample: &crate::history::Sample| {
            sample.house_w
        }),
        in_kw(history, date, width, |sample: &crate::history::Sample| {
            sample.export_w
        }),
    )
}

fn flow_chart(frame: &mut Frame, area: Rect, app: &App) {
    let span_minutes = 24.0 * 60.0;
    let block = panel(format!(
        "Flujo de energía · {}",
        app.history_date.format("%d/%m/%Y")
    ));
    let inner = block.inner(area);
    let sample_width = inner.width.saturating_sub(10).max(2) as usize;

    let (produced, house, exported) =
        flow_series_for_day(&app.history, app.history_date, sample_width);

    frame.render_widget(block, area);

    if produced.is_empty() && house.is_empty() && exported.is_empty() {
        frame.render_widget(
            Paragraph::new("Sin muestras guardadas para el día seleccionado.")
                .alignment(Alignment::Center)
                .style(Style::default().fg(Color::Gray)),
            inner,
        );
        return;
    }

    // Las series ya están en kW, igual que el eje Y.
    let y_max = series_ceiling(&[&produced, &house, &exported]);
    let x_max = span_minutes;

    let axis_style = Style::default()
        .fg(Color::Gray)
        .add_modifier(Modifier::BOLD);
    let x_labels = vec![
        Line::from(Span::styled("00:00", axis_style)),
        Line::from(Span::styled("12:00", axis_style)),
        Line::from(Span::styled("24:00", axis_style)),
    ];
    let y_labels = vec![
        Line::from(Span::styled("0", axis_style)),
        Line::from(Span::styled(format!("{:.1}", y_max / 2.0), axis_style)),
        Line::from(Span::styled(format!("{y_max:.1}"), axis_style)),
    ];

    let datasets = vec![
        Dataset::default()
            .name("Producción AC")
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Green))
            .data(&produced),
        Dataset::default()
            .name("Consumo casa")
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Magenta))
            .data(&house),
        Dataset::default()
            .name("Exportado a red")
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Cyan))
            .data(&exported),
    ];

    let chart = Chart::new(datasets)
        .x_axis(
            Axis::default()
                .title(Line::from(Span::styled("tiempo", axis_style)))
                .bounds([0.0, x_max])
                .labels(x_labels)
                .style(axis_style),
        )
        .y_axis(
            Axis::default()
                .title(Line::from(Span::styled("kW", axis_style)))
                .bounds([0.0, y_max])
                .labels(y_labels)
                .style(axis_style),
        )
        .legend_position(Some(LegendPosition::Top))
        .hidden_legend_constraints((Constraint::Min(0), Constraint::Ratio(1, 4)));

    frame.render_widget(chart, inner);
}

fn push_metric(spans: &mut Vec<Span<'static>>, label: &str, watts: f64, color: Color) {
    spans.push(Span::styled(
        format!("{label}: "),
        Style::default()
            .fg(Color::Gray)
            .add_modifier(Modifier::BOLD),
    ));
    spans.push(Span::styled(
        format!("{:.2} kW", watts / 1_000.0),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    ));
}

fn chart_ceiling(value: f64) -> f64 {
    let padded = (value * 1.15).max(0.1);
    (padded * 10.0).ceil() / 10.0
}

/// Techo del eje Y en kW a partir de series ya expresadas en kW.
fn series_ceiling(series: &[&Series; 3]) -> f64 {
    let max_kw = series
        .iter()
        .flat_map(|points| points.iter())
        .map(|(_, kw)| *kw)
        .fold(0.0, f64::max);
    chart_ceiling(max_kw)
}

fn control_screen(frame: &mut Frame, area: Rect, app: &App) {
    let columns =
        Layout::horizontal([Constraint::Percentage(54), Constraint::Percentage(46)]).split(area);
    let right = Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(columns[1]);

    let block = panel("Estado del control de exportación");
    let mut lines = Vec::new();

    match app
        .snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.export.as_ref())
    {
        Some(export) => {
            lines.push(kv("Modo", Span::raw(export.mode_name().to_string())));
            lines.push(kv("Resumen", Span::raw(export.summary())));
            lines.push(kv("Registro 47415", Span::raw(export.mode.to_string())));
            lines.push(kv(
                "Registro 47416",
                Span::raw(format!("{} W", export.limit_w)),
            ));
            lines.push(kv(
                "Registro 47418",
                Span::raw(format!("{:.1} %", export.limit_pct)),
            ));
        }
        None => {
            lines.push(Line::from(Span::styled(
                "El inversor no ha expuesto el bloque de límite de exportación.",
                Style::default().fg(Color::Gray),
            )));
        }
    }

    lines.push(Line::raw(""));
    lines.push(kv(
        "Sesión instalador",
        match &app.session {
            Session::Active => Span::styled("activa", Style::default().fg(Color::Green)),
            Session::Failed(error) => Span::styled(error.clone(), Style::default().fg(Color::Red)),
            Session::Unknown => Span::styled("desconocida", Style::default().fg(Color::Gray)),
        },
    ));
    lines.push(kv(
        "Modo escritura",
        if app.config.control.read_only {
            Span::styled(
                "bloqueado por control.read_only = true",
                Style::default().fg(Color::Yellow),
            )
        } else if app.write_armed {
            Span::styled("activado (F2)", Style::default().fg(Color::Green))
        } else {
            Span::styled("desactivado (F2)", Style::default().fg(Color::Gray))
        },
    ));

    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "Acciones",
        Style::default().add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from("  w   límite por potencia (W)"));
    lines.push(Line::from("  p   límite por porcentaje (%)"));
    lines.push(Line::from("  z   exportación cero        (exige ENVIAR)"));
    lines.push(Line::from("  u   sin límite              (exige ENVIAR)"));
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "Toda escritura muestra antes/después y pide confirmación. No hay envío con una sola tecla.",
        Style::default().fg(Color::DarkGray),
    )));

    frame.render_widget(Paragraph::new(lines).block(block), columns[0]);

    outcome_panel(frame, right[0], app);
    events_panel(frame, right[1], app, "Registro de la sesión", 10);
}

fn outcome_panel(frame: &mut Frame, area: Rect, app: &App) {
    let block = panel("Último comando");
    let mut lines = Vec::new();

    match &app.last_outcome {
        Some(outcome) => {
            lines.push(kv(
                "Resultado",
                if outcome.success {
                    Span::styled("correcto", Style::default().fg(Color::Green))
                } else {
                    Span::styled("fallido", Style::default().fg(Color::Red))
                },
            ));
            lines.push(kv("Acción", Span::raw(outcome.label.clone())));
            lines.push(kv("Mensaje", Span::raw(outcome.message.clone())));
            if let Some(error) = &outcome.error {
                lines.push(kv(
                    "Error",
                    Span::styled(error.clone(), Style::default().fg(Color::Red)),
                ));
            }
            if let Some(before) = &outcome.before {
                lines.push(kv("Antes", Span::raw(before.summary())));
            }
            if let Some(after) = &outcome.after {
                lines.push(kv("Después", Span::raw(after.summary())));
            }
            lines.push(kv(
                "Duración",
                Span::raw(format!("{} ms", outcome.duration_ms)),
            ));
        }
        None => {
            lines.push(Line::from(Span::styled(
                "No se ha enviado ningún comando en esta sesión.",
                Style::default().fg(Color::Gray),
            )));
        }
    }

    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn diagnostics_screen(frame: &mut Frame, area: Rect, app: &App) {
    let columns =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).split(area);

    let identity = panel("Identidad y conexión");
    let mut lines = Vec::new();

    if let Some(snapshot) = app.snapshot.as_ref() {
        let info = &snapshot.info;
        lines.push(kv("Modelo", Span::raw(info.model.clone())));
        lines.push(kv("Número de serie", Span::raw(info.serial.clone())));
        lines.push(kv("PN", Span::raw(info.pn.clone())));
        lines.push(kv("Firmware", Span::raw(info.firmware.clone())));
        lines.push(kv(
            "Model ID",
            Span::raw(match info.model_id {
                Some(id) => format!("0x{id:04X}"),
                None => "—".into(),
            }),
        ));
        lines.push(kv(
            "Potencia nominal",
            Span::raw(fmt_opt(info.rated_power_w.map(|v| v as f64), "W", 0)),
        ));
        lines.push(kv(
            "P_MAX",
            Span::raw(fmt_opt(info.pmax_w.map(|v| v as f64), "W", 0)),
        ));
        lines.push(kv(
            "S_MAX",
            Span::raw(fmt_opt(info.smax_va.map(|v| v as f64), "VA", 0)),
        ));
        lines.push(kv(
            "Strings PV",
            Span::raw(
                info.nb_pv_strings
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "—".into()),
            ),
        ));
        lines.push(kv(
            "Seguidores MPP",
            Span::raw(
                info.nb_mpp_tracks
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "—".into()),
            ),
        ));
    } else {
        lines.push(Line::from(Span::styled(
            "Sin identidad leída.",
            Style::default().fg(Color::Gray),
        )));
    }

    lines.push(Line::raw(""));
    lines.push(kv(
        "Endpoint",
        Span::raw(format!(
            "{}:{} · unit {} · {}",
            app.config.connection.host,
            app.config.connection.port,
            app.config.connection.unit_id,
            app.config.connection.framing
        )),
    ));
    lines.push(kv(
        "Intervalo de sondeo",
        Span::raw(format!("{} ms", app.config.polling.fast_ms)),
    ));
    lines.push(kv(
        "Configuración",
        Span::raw(crate::config::Config::default_path().display().to_string()),
    ));
    let log_dir = match app.config.log_dir() {
        Ok(path) => path.display().to_string(),
        Err(error) => format!("No disponible: {error}"),
    };
    lines.push(kv("Logs", Span::raw(log_dir)));
    lines.push(kv(
        "Sesión",
        match &app.session {
            Session::Active => Span::styled("activa", Style::default().fg(Color::Green)),
            Session::Failed(error) => Span::styled(error.clone(), Style::default().fg(Color::Red)),
            Session::Unknown => Span::styled("desconocida", Style::default().fg(Color::Gray)),
        },
    ));

    frame.render_widget(Paragraph::new(lines).block(identity), columns[0]);
    events_panel(frame, columns[1], app, "Eventos y diagnóstico", 16);
}

fn help_screen(frame: &mut Frame, area: Rect, app: &App) {
    let block = panel("Ayuda y seguridad");
    let mut lines = vec![
        Line::from(Span::styled(
            "Navegación",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from("  1-6          cambiar de pantalla"),
        Line::from("  Tab / ← / →  cambiar de pantalla (excepto Histórico)"),
        Line::from("  Histórico: ← / → día anterior / siguiente, hasta hoy"),
        Line::from("  F5           forzar una lectura del inversor"),
        Line::from("  ?            esta ayuda"),
        Line::from("  q / Ctrl+C   salir"),
        Line::raw(""),
        Line::from(Span::styled(
            "Escritura segura",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from("  F2           activar o desactivar el modo escritura"),
        Line::from("  Toda escritura exige modo escritura + confirmación explícita."),
        Line::from("  Exportación cero y sin límite exigen escribir ENVIAR."),
        Line::from("  Antes y después se muestran los valores reales de los registros."),
        Line::from("  Tras escribir, se releen los registros y se verifica el resultado."),
        Line::from("  Si algo falla, se intenta restaurar el estado anterior."),
        Line::raw(""),
        Line::from(Span::styled(
            "Configuración",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from("  control.read_only = true impide cualquier escritura."),
        Line::from("  La contraseña de instalador se lee de INVERSOR_PASSWORD."),
        Line::from("  El SDongle admite un único cliente Modbus a la vez."),
        Line::from("  Usa `homepvadmin probe` para comprobar puerto y unit id."),
        Line::raw(""),
    ];

    if app.config.control.read_only {
        lines.push(Line::from(Span::styled(
            "Ahora mismo: SOLO LECTURA.",
            Style::default().fg(Color::Yellow),
        )));
    } else if app.write_armed {
        lines.push(Line::from(Span::styled(
            "Ahora mismo: MODO ESCRITURA activado.",
            Style::default().fg(Color::Green),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "Ahora mismo: escritura desactivada (F2 para activarla).",
            Style::default().fg(Color::Gray),
        )));
    }

    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn modal_overlay(frame: &mut Frame, area: Rect, modal: &Modal, app: &App) {
    match modal {
        Modal::Prompt(prompt) => prompt_modal(frame, centered(area, 66, 34), prompt),
        Modal::Confirm(confirm) => confirm_modal(frame, centered(area, 76, 66), confirm, app),
        Modal::Typed(typed) => typed_modal(frame, centered(area, 70, 46), typed),
        Modal::Result(outcome) => result_modal(frame, centered(area, 72, 62), outcome),
        Modal::Message { title, body, level } => {
            message_modal(frame, centered(area, 64, 36), title, body, *level)
        }
    }
}

fn prompt_modal(frame: &mut Frame, area: Rect, prompt: &Prompt) {
    frame.render_widget(Clear, area);
    let mut lines = vec![
        Line::from(Span::styled(
            prompt.hint(),
            Style::default().fg(Color::Gray),
        )),
        Line::raw(""),
        Line::from(vec![
            Span::styled("›  ", Style::default().fg(Color::Cyan)),
            Span::styled(
                format!("{}_", prompt.input),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
    ];

    if let Some(error) = &prompt.error {
        lines.push(Line::from(Span::styled(
            error.clone(),
            Style::default().fg(Color::Red),
        )));
    }

    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "Enter: revisar el comando · Esc: cancelar",
        Style::default().fg(Color::DarkGray),
    )));

    let block = Block::default()
        .borders(Borders::ALL)
        .title(prompt.title().to_string())
        .border_style(Style::default().fg(Color::Cyan));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn confirm_modal(frame: &mut Frame, area: Rect, confirm: &Confirm, app: &App) {
    frame.render_widget(Clear, area);

    let (model, serial) = app
        .snapshot
        .as_ref()
        .map(|snapshot| {
            (
                snapshot.info.display_name().to_string(),
                snapshot.info.serial.clone(),
            )
        })
        .unwrap_or_else(|| ("—".to_string(), "—".to_string()));

    let mut lines = vec![
        Line::from(vec![
            Span::styled("Equipo: ", Style::default().fg(Color::Gray)),
            Span::raw(model),
            Span::styled("   Serie: ", Style::default().fg(Color::Gray)),
            Span::raw(serial),
        ]),
        Line::raw(""),
        Line::from(vec![
            Span::styled("Acción: ", Style::default().fg(Color::Gray)),
            Span::styled(
                confirm.command.label(),
                Style::default().add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(vec![
            Span::styled("Ahora: ", Style::default().fg(Color::Gray)),
            Span::raw(confirm.before.summary()),
        ]),
        Line::from(vec![
            Span::styled("Después: ", Style::default().fg(Color::Gray)),
            Span::styled(
                expected_summary(&confirm.command),
                Style::default().fg(Color::Yellow),
            ),
        ]),
        Line::raw(""),
        Line::from(vec![
            Span::styled("Registros: ", Style::default().fg(Color::Gray)),
            Span::raw(confirm.command.register_plan()),
        ]),
        Line::from(Span::styled(
            "Verificación: se releerán los registros y se comparará lo leído con lo solicitado.",
            Style::default().fg(Color::Gray),
        )),
        Line::raw(""),
    ];

    if confirm.command.requires_typed_confirmation() {
        lines.push(Line::from(Span::styled(
            "Este comando exige además escribir ENVIAR.",
            Style::default().fg(Color::Yellow),
        )));
        lines.push(Line::raw(""));
    }

    let cancel = if confirm.send_focus {
        Span::raw("   Cancelar   ")
    } else {
        Span::styled(
            " ► Cancelar ◄ ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
    };
    let send = if confirm.send_focus {
        Span::styled(
            " ► Enviar comando ◄ ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::raw("   Enviar comando   ")
    };

    lines.push(Line::from(vec![cancel, Span::raw("        "), send]));
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "← → cambia el foco · Enter selecciona · Esc cancela · el foco inicial es Cancelar",
        Style::default().fg(Color::DarkGray),
    )));

    let block = Block::default()
        .borders(Borders::ALL)
        .title(Line::from(Span::styled(
            " ⚠  CONFIRMAR ESCRITURA EN EL INVERSOR ",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )))
        .border_style(Style::default().fg(Color::Yellow));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn typed_modal(frame: &mut Frame, area: Rect, typed: &Typed) {
    frame.render_widget(Clear, area);

    let mut lines = vec![
        Line::from(vec![
            Span::styled("Acción: ", Style::default().fg(Color::Gray)),
            Span::raw(typed.confirm.command.label()),
        ]),
        Line::raw(""),
        Line::from(Span::styled(
            "Este comando cambia de forma importante el comportamiento de la instalación.",
            Style::default().fg(Color::Yellow),
        )),
        Line::from("Para confirmar, escribe ENVIAR en mayúsculas:"),
        Line::raw(""),
        Line::from(vec![
            Span::styled("›  ", Style::default().fg(Color::Red)),
            Span::styled(
                format!("{}_", typed.input),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
    ];

    if let Some(error) = &typed.error {
        lines.push(Line::from(Span::styled(
            error.clone(),
            Style::default().fg(Color::Red),
        )));
    }

    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "Enter valida · Esc vuelve a la revisión",
        Style::default().fg(Color::DarkGray),
    )));

    let block = Block::default()
        .borders(Borders::ALL)
        .title(Line::from(Span::styled(
            " CONFIRMACIÓN REFORZADA ",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )))
        .border_style(Style::default().fg(Color::Red));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn result_modal(frame: &mut Frame, area: Rect, outcome: &crate::huawei::CommandOutcome) {
    frame.render_widget(Clear, area);

    let (heading, color) = if outcome.success {
        (" ✔  COMANDO VERIFICADO ", Color::Green)
    } else {
        (" ✖  COMANDO FALLIDO ", Color::Red)
    };

    let mut lines = vec![
        Line::from(vec![
            Span::styled("Acción: ", Style::default().fg(Color::Gray)),
            Span::raw(outcome.label.clone()),
        ]),
        Line::from(vec![
            Span::styled("Mensaje: ", Style::default().fg(Color::Gray)),
            Span::styled(outcome.message.clone(), Style::default().fg(color)),
        ]),
    ];

    if let Some(error) = &outcome.error {
        lines.push(Line::from(vec![
            Span::styled("Error: ", Style::default().fg(Color::Gray)),
            Span::styled(error.clone(), Style::default().fg(Color::Red)),
        ]));
    }

    lines.push(Line::raw(""));
    if let Some(before) = &outcome.before {
        lines.push(Line::from(vec![
            Span::styled("Antes: ", Style::default().fg(Color::Gray)),
            Span::raw(before.summary()),
        ]));
    }
    if let Some(after) = &outcome.after {
        lines.push(Line::from(vec![
            Span::styled("Después: ", Style::default().fg(Color::Gray)),
            Span::raw(after.summary()),
        ]));
    }
    lines.push(Line::from(vec![
        Span::styled("Duración: ", Style::default().fg(Color::Gray)),
        Span::raw(format!("{} ms", outcome.duration_ms)),
    ]));

    if !outcome.registers.is_empty() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "Cambios de registros",
            Style::default().add_modifier(Modifier::BOLD),
        )));
        for register in &outcome.registers {
            lines.push(Line::from(format!("  {register}")));
        }
    }

    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "Enter o Esc para cerrar",
        Style::default().fg(Color::DarkGray),
    )));

    let block = Block::default()
        .borders(Borders::ALL)
        .title(Line::from(Span::styled(
            heading,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        )))
        .border_style(Style::default().fg(color));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn message_modal(frame: &mut Frame, area: Rect, title: &str, body: &str, level: Level) {
    frame.render_widget(Clear, area);
    let color = level_color(level);
    let lines = vec![
        Line::from(Span::styled(
            body.to_string(),
            Style::default().fg(Color::Gray),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            "Enter o Esc para cerrar",
            Style::default().fg(Color::DarkGray),
        )),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Line::from(Span::styled(
            format!(" {title} "),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        )))
        .border_style(Style::default().fg(color));
    frame.render_widget(
        Paragraph::new(lines).block(block).wrap(Wrap { trim: true }),
        area,
    );
}

fn centered(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let vertical = Layout::vertical([
        Constraint::Percentage((100 - percent_y) / 2),
        Constraint::Percentage(percent_y),
        Constraint::Percentage((100 - percent_y) / 2),
    ])
    .split(area);
    Layout::horizontal([
        Constraint::Percentage((100 - percent_x) / 2),
        Constraint::Percentage(percent_x),
        Constraint::Percentage((100 - percent_x) / 2),
    ])
    .split(vertical[1])[1]
}

fn expected_summary(command: &ExportCommand) -> String {
    match command {
        ExportCommand::SetWatts(watts) => format!("máximo {watts} W vertidos a la red"),
        ExportCommand::SetPercent(percent) => {
            format!("máximo {percent:.1} % de la potencia a la red")
        }
        ExportCommand::Zero => "no se verterá energía a la red".to_string(),
        ExportCommand::Unlimited => "sin límite de exportación".to_string(),
    }
}

fn kv(label: &str, value: Span<'static>) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label}: "), Style::default().fg(Color::Gray)),
        value,
    ])
    .style(Style::default().add_modifier(Modifier::BOLD))
}

fn fmt_opt(value: Option<f64>, unit: &str, decimals: usize) -> String {
    match value {
        Some(value) => {
            if unit.is_empty() {
                format!("{value:.decimals$}")
            } else {
                format!("{value:.decimals$} {unit}")
            }
        }
        None => "—".to_string(),
    }
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Info => "INFO",
        Level::Success => " OK ",
        Level::Warn => "AVISO",
        Level::Error => "ERROR",
    }
}

fn level_color(level: Level) -> Color {
    match level {
        Level::Info => Color::Cyan,
        Level::Success => Color::Green,
        Level::Warn => Color::Yellow,
        Level::Error => Color::Red,
    }
}

#[allow(dead_code)]
fn snapshot_label(snapshot: &Snapshot) -> String {
    format!(
        "{} · {} · {}",
        snapshot.info.display_name(),
        snapshot.info.serial,
        snapshot.at.format("%H:%M:%S")
    )
}

#[allow(dead_code)]
fn now_label() -> String {
    Local::now().format("%H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::{History, Sample};

    fn sample(house_w: f64, export_w: f64, import_w: f64) -> Sample {
        Sample {
            at: Local::now(),
            pv_w: 4_400.0,
            ac_w: 4_400.0,
            house_w,
            import_w,
            export_w,
            energy_imported_kwh: None,
            energy_exported_kwh: None,
            limit_w: None,
        }
    }

    #[test]
    fn flow_series_are_in_kilowatts() {
        let mut history = History::new(10);
        history.push(sample(5_200.0, 1_000.0, 800.0));
        let now = chrono::Local::now();
        let (produced, house, exported) = flow_series_for_day(&history, now.date_naive(), 100);
        assert_eq!(produced.last().unwrap().1, 4.4);
        assert_eq!(house.last().unwrap().1, 5.2);
        assert_eq!(exported.last().unwrap().1, 1.0);
    }

    #[test]
    fn ceiling_grows_with_the_peak() {
        // El 1.5 que se ve ahora no es un tope: sale de un máximo de ~1.3 kW.
        assert_eq!(chart_ceiling(1.3), 1.5);
        // Un pico de 3.2 kW escala el eje por encima de la potencia instalada.
        assert_eq!(chart_ceiling(3.2), 3.7);
        assert!(chart_ceiling(3.2) > 3.2);
    }

    #[test]
    fn flow_series_fit_inside_the_kilowatt_axis() {
        let mut history = History::new(10);
        history.push(sample(5_200.0, 1_000.0, 800.0));

        let now = chrono::Local::now();
        let (produced, house, exported) = flow_series_for_day(&history, now.date_naive(), 100);
        let ceiling = series_ceiling(&[&produced, &house, &exported]);
        let max_kw = produced
            .iter()
            .chain(house.iter())
            .chain(exported.iter())
            .map(|(_, kw)| *kw)
            .fold(0.0, f64::max);
        // Si los datos y el eje mezclan W y kW, el techo quedaría muy por
        // debajo del máximo y las líneas desaparecerían.
        assert!(ceiling >= max_kw);
        assert!(ceiling < max_kw * 2.0);
    }
}
