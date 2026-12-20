use super::{operate, Member};
use aimdb_client::{AimxConnection, ClientError};
use anyhow::Result;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use fleet_contracts::{PowerReadingV2, DELTA, HUB};
use ratatui::{
    prelude::*,
    widgets::{Block, Paragraph, Sparkline},
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use tokio::time::{interval, timeout, Interval};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Palette {
    teal: Color,
    muted: Color,
    background: Color,
    selection: Color,
}

impl Palette {
    const RGB: Self = Self {
        teal: Color::Rgb(45, 212, 191),
        muted: Color::Rgb(148, 163, 184),
        background: Color::Rgb(10, 18, 32),
        selection: Color::Rgb(22, 51, 67),
    };

    const INDEXED: Self = Self {
        teal: Color::Indexed(43),
        muted: Color::Indexed(146),
        background: Color::Indexed(233),
        selection: Color::Indexed(23),
    };

    const BASIC: Self = Self {
        teal: Color::Cyan,
        muted: Color::Gray,
        background: Color::Black,
        selection: Color::Blue,
    };

    fn detect() -> Self {
        let read = |key| std::env::var(key).unwrap_or_default();
        Self::select(&read("TERM_PROGRAM"), &read("COLORTERM"), &read("TERM"))
    }

    fn select(program: &str, colorterm: &str, term: &str) -> Self {
        // Apple Terminal can inherit a truecolor hint from the shell.
        if program == "Apple_Terminal" {
            return Self::INDEXED;
        }
        if program == "vscode"
            || colorterm.eq_ignore_ascii_case("truecolor")
            || colorterm.eq_ignore_ascii_case("24bit")
            || term.ends_with("-direct")
        {
            Self::RGB
        } else if term.contains("256color") {
            Self::INDEXED
        } else {
            Self::BASIC
        }
    }
}

const HISTORY: usize = 32;

#[derive(Default)]
struct Meter {
    last: Option<(PowerReadingV2, Instant)>,
    history: Vec<u64>,
    live: bool,
}

impl Meter {
    fn observe(&mut self, value: PowerReadingV2, now: Instant) {
        if self.last.is_some_and(|(old, _)| old.sample == value.sample) {
            return;
        }
        self.last = Some((value, now));
        if self.history.len() == HISTORY {
            self.history.remove(0);
        }
        self.history.push(value.milliwatts.into());
    }

    fn fresh(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|(_, seen)| now.duration_since(seen) < Duration::from_secs(3))
    }
}

struct Row {
    name: &'static str,
    version: Option<u32>,
    stopped: bool,
    meter: Meter,
}

impl Row {
    fn action(&self, key: char) -> Option<&'static str> {
        match (self.version?, key) {
            (1, 'u') => Some("upgrade"),
            (2, 'd') => Some("downgrade"),
            (_, 's') => Some(if self.stopped { "start" } else { "stop" }),
            _ => None,
        }
    }

    fn controls(&self, width: u16, muted: Color) -> Text<'static> {
        if self.version.is_none() {
            return "  ↑↓ Select   STM32 · read only   E Endpoints   Q Quit".into();
        }
        let shortcut = |key, label: &'static str| {
            if self.action(key).is_some() {
                Span::raw(label)
            } else {
                format!("{label} (locked)").fg(muted).dim()
            }
        };
        let mut first = Line::from(vec![
            "  ↑↓ Select   ".into(),
            shortcut('u', "U Upgrade"),
            "   ".into(),
            shortcut('d', "D Downgrade"),
        ]);
        let rest = "   S Stop/Start   E Endpoints   Q Quit";
        if first.width() + rest.len() > width as usize {
            Text::from(vec![first, Line::raw(rest)])
        } else {
            first.push_span(rest);
            first.into()
        }
    }
}

struct Dashboard {
    palette: Palette,
    rows: Vec<Row>,
    selected: usize,
    events: VecDeque<String>,
    started: Instant,
    endpoints: String,
    details: bool,
    hub: String,
    connection: Option<AimxConnection>,
    refresh: Interval,
    next_sample: Instant,
    busy: Option<&'static str>,
}

// Only Delta uses the upper 32 sample bits as a random boot ID.
// Host stations use supervisor generations instead.
fn delta_boot_id(rows: &[Row]) -> Option<u64> {
    let delta = rows.iter().find(|row| row.name == "delta")?;
    Some(delta.meter.last?.0.sample >> 32)
}

fn reboot_event(before: Option<u64>, after: Option<u64>) -> Option<String> {
    let (old, new) = (before?, after?);
    (old != new).then(|| format!("delta reboot detected · {old} → {new}"))
}

impl Dashboard {
    fn log(&mut self, message: String) {
        let t = self.started.elapsed().as_secs();
        self.events
            .push_front(format!("  {:02}:{:02}   {message}", t / 60, t % 60));
        self.events.truncate(8);
    }

    async fn sample(&mut self) -> Result<()> {
        if self.connection.is_none() {
            self.connection = Some(AimxConnection::connect(&self.hub).await?);
        }
        let conn = self.connection.as_ref().unwrap();
        for (row, key) in self.rows.iter_mut().zip(HUB.into_iter().chain([DELTA])) {
            if row.stopped {
                continue;
            }
            let record = match conn.get_record(key.as_ref()).await {
                // A configured board may not have sent its first sample yet.
                Err(ClientError::ServerError { code, .. }) if code == "no_value" => continue,
                result => result?,
            };
            row.meter
                .observe(serde_json::from_value(record.value)?, Instant::now());
        }
        Ok(())
    }

    async fn tick(&mut self, terminal: &mut ratatui::DefaultTerminal) -> Result<Option<char>> {
        self.refresh.tick().await;
        let previous_boot = delta_boot_id(&self.rows);
        if Instant::now() >= self.next_sample {
            self.next_sample = Instant::now() + Duration::from_millis(450);
            if !matches!(
                timeout(Duration::from_millis(150), self.sample()).await,
                Ok(Ok(()))
            ) {
                self.connection = None;
            }
        }
        for i in 0..self.rows.len() {
            let row = &mut self.rows[i];
            let live = !row.stopped && row.meter.fresh(Instant::now());
            if row.meter.live != live {
                row.meter.live = live;
                let name = row.name;
                self.log(format!(
                    "{name}  {}",
                    if live {
                        "receiving samples"
                    } else {
                        "feed paused"
                    }
                ));
            }
        }
        if let Some(event) = reboot_event(previous_boot, delta_boot_id(&self.rows)) {
            self.log(event);
        }
        terminal.draw(|frame| self.draw(frame))?;
        while event::poll(Duration::ZERO)? {
            let Event::Key(key) = event::read()? else {
                continue;
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            let n = self.rows.len();
            match key.code {
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(Some('q'))
                }
                KeyCode::Char('q' | 'Q') => return Ok(Some('q')),
                KeyCode::Char('e' | 'E') => self.details = !self.details,
                KeyCode::Esc => self.details = false,
                _ if self.details || self.busy.is_some() => (),
                KeyCode::Up => self.selected = (self.selected + n - 1) % n,
                KeyCode::Down => self.selected = (self.selected + 1) % n,
                KeyCode::Char(c) if key.kind == KeyEventKind::Press && "uUdDsS".contains(c) => {
                    return Ok(Some(c.to_ascii_lowercase()))
                }
                _ => (),
            }
        }
        Ok(None)
    }
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        ratatui::restore();
    }
}

pub(super) async fn run(
    stations: &mut [Member],
    hub: &mut Member,
    generation: &mut u32,
    delta: Option<&str>,
) -> Result<()> {
    let mut endpoints = String::new();
    let mut rows = Vec::new();
    for m in stations.iter() {
        rows.push(Row {
            name: m.name,
            version: Some(m.version),
            stopped: false,
            meter: Meter::default(),
        });
        endpoints.push_str(&format!("{}=unix://{}\n", m.name, m.link.display()));
    }
    endpoints.push_str(&format!("hub=unix://{}\n", hub.link.display()));
    if let Some(address) = delta {
        let serial = address.starts_with("serial://");
        rows.push(Row {
            name: "delta",
            version: None,
            stopped: false,
            meter: Meter::default(),
        });
        if serial {
            endpoints.push_str("# Delta over USB · read through hub");
        } else {
            endpoints.push_str(&format!("delta={address}"));
        }
    }
    let mut ui = Dashboard {
        palette: Palette::detect(),
        rows,
        selected: 0,
        events: VecDeque::new(),
        started: Instant::now(),
        endpoints,
        details: false,
        hub: hub.link.to_string_lossy().into_owned(),
        connection: None,
        refresh: interval(Duration::from_millis(80)),
        next_sample: Instant::now(),
        busy: None,
    };
    ui.refresh
        .set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let _restore = Restore;
    let mut terminal = ratatui::try_init()?;
    loop {
        hub.check()?;
        for m in stations.iter_mut() {
            m.check()?;
        }
        let Some(key) = ui.tick(&mut terminal).await? else {
            continue;
        };
        if key == 'q' {
            return Ok(());
        }
        let i = ui.selected;
        let Some(action) = ui.rows[i].action(key) else {
            continue;
        };
        let m = &mut stations[i];
        ui.busy = Some(action);
        ui.rows[i].stopped = true;
        ui.log(format!("{} · {action} requested", m.name));
        {
            let operation = operate(m, hub, generation, action, false);
            tokio::pin!(operation);
            loop {
                tokio::select! {
                    result = &mut operation => {result?; break;}
                    input = ui.tick(&mut terminal) => if input? == Some('q') {return Ok(());}
                }
            }
        }
        ui.next_sample = Instant::now();
        ui.busy = None;
        ui.rows[i].version = Some(m.version);
        ui.rows[i].stopped = m.child.is_none();
        ui.log(format!("{} · {action} complete · v{}", m.name, m.version));
    }
}

fn number(n: u64) -> String {
    if n < 1000 {
        n.to_string()
    } else {
        format!("{},{:03}", number(n / 1000), n % 1000)
    }
}

impl Dashboard {
    fn draw(&self, f: &mut Frame) {
        let colors = self.palette;
        let area = f.area();
        f.render_widget(
            Block::default().bg(colors.background).fg(Color::White),
            area,
        );
        if area.width < 60 || area.height < 17 {
            f.render_widget(
                Paragraph::new("Resize to 60 × 17 · Q quit").fg(colors.teal),
                area,
            );
            return;
        }
        let [title, body, keys] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(0),
            Constraint::Length(2),
        ])
        .areas(area);
        let live = self.rows.iter().filter(|r| r.meter.live).count();
        f.render_widget(
            Line::from(vec![
                "  AimDB  ".bold().fg(colors.background).bg(colors.teal),
                "  Talk to Your Fleet".bold(),
                format!("    ● {live}/{} live", self.rows.len()).fg(colors.teal),
            ]),
            title,
        );
        let help = if self.details {
            Text::raw("  E  Back    Q  Quit")
        } else if self.busy.is_some() {
            Text::raw("  Working…    E Endpoints    Q Quit")
        } else {
            self.rows[self.selected].controls(area.width, colors.muted)
        };
        f.render_widget(Paragraph::new(help).fg(colors.teal), keys);
        if self.details {
            f.render_widget(
                Paragraph::new(format!(
                    "\n{}\n\naimdb --connect \"$hub\" record get alpha\naimdb mcp",
                    self.endpoints
                ))
                .block(
                    Block::default()
                        .borders(ratatui::widgets::Borders::TOP)
                        .title(" Endpoints · copy into a second shell ")
                        .border_style(colors.muted),
                )
                .wrap(Default::default()),
                body,
            );
            return;
        }
        let [fleet, hub, events] = Layout::vertical([
            Constraint::Length(self.rows.len() as u16 + 3),
            Constraint::Length(3),
            Constraint::Min(0),
        ])
        .areas(body);
        let panel = |title| {
            Block::bordered()
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(colors.muted)
                .title(Line::styled(title, Style::new().fg(colors.teal).bold()))
        };
        let mut stations = panel(" Stations ");
        if let Some(id) = delta_boot_id(&self.rows) {
            stations = stations.title_top(
                Line::from(format!(" Delta boot ID {id} "))
                    .fg(colors.teal)
                    .right_aligned(),
            );
        }
        f.render_widget(stations, fleet);
        let inner = fleet.inner(Margin::new(1, 1));
        let wide = inner.width >= 60;
        let mut total = 0u64;
        let mut held = 0;
        for (index, line) in inner.rows().enumerate() {
            let [name, state, source, mw, trend] = Layout::horizontal([
                Constraint::Length(10),
                Constraint::Length(12),
                Constraint::Length(17),
                Constraint::Length(16),
                Constraint::Min(0),
            ])
            .areas(line);
            if index == 0 {
                for (a, t) in [
                    (name, "  Station"),
                    (state, "Feed"),
                    (source, "Source"),
                    (mw, "Hub · mW"),
                    (trend, "Trend"),
                ] {
                    if a.width >= t.len() as u16 && (a != trend || wide) {
                        f.render_widget(t.fg(colors.muted), a);
                    }
                }
                continue;
            }
            let row = &self.rows[index - 1];
            let selected = self.selected == index - 1;
            if selected {
                f.render_widget(Block::default().bg(colors.selection), line);
            }
            f.render_widget(
                format!("{} {}", if selected { "›" } else { " " }, row.name)
                    .fg(if selected { colors.teal } else { Color::White })
                    .bold(),
                name,
            );
            let status = if let Some(action) = self.busy.filter(|_| selected) {
                action
            } else if row.stopped {
                "stopped"
            } else if row.meter.live {
                "live"
            } else if row.meter.last.is_some() {
                "stale"
            } else {
                "waiting"
            };
            f.render_widget(
                status.fg(if row.meter.live {
                    Color::Green
                } else {
                    Color::Yellow
                }),
                state,
            );
            let mut label = row.version.map_or("STM32".into(), |v| format!("v{v}"));
            if let Some((value, _)) = row.meter.last {
                let power = u64::from(value.milliwatts);
                total += power;
                if !row.meter.live {
                    held += 1;
                } else {
                    label = match row.version {
                        Some(1) => format!("v1  {} W", power / 1000),
                        Some(_) if power >= 1_000_000 => format!("v2 {power} mW"),
                        Some(_) => format!("v2  {} mW", number(power)),
                        None => "STM32".into(),
                    };
                }
                f.render_widget(
                    number(power).fg(if row.meter.live {
                        Color::White
                    } else {
                        colors.muted
                    }),
                    mw,
                );
                if wide {
                    let history = &row.meter.history;
                    let min = history.iter().min().copied().unwrap_or_default();
                    // Keep the smallest sample visible in a one-cell sparkline.
                    let floor = (history.iter().max().copied().unwrap_or(min) - min) / 7 + 1;
                    let values: Vec<_> = history
                        .iter()
                        .rev()
                        .take(trend.width as usize)
                        .rev()
                        .map(|n| n - min + floor)
                        .collect();
                    f.render_widget(
                        Sparkline::default().data(&values).style(if row.meter.live {
                            colors.teal
                        } else {
                            colors.muted
                        }),
                        trend,
                    );
                }
            }
            f.render_widget(label, source);
        }
        f.render_widget(
            Paragraph::new(format!(
                "  {} mW    ·    {held} held    ·    {} live",
                number(total),
                live
            ))
            .block(panel(" Hub · latest readings "))
            .bold(),
            hub,
        );
        f.render_widget(
            Paragraph::new(
                self.events
                    .iter()
                    .cloned()
                    .map(Line::from)
                    .collect::<Vec<_>>(),
            )
            .block(panel(" Events · newest first ")),
            events,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_changed_delta_boot_id_signals_a_reboot() {
        let mut rows = [Row {
            name: "delta",
            version: None,
            stopped: false,
            meter: Meter::default(),
        }];
        let now = Instant::now();
        let mut observe = |boot: u64, tick: u64, seconds| {
            let before = delta_boot_id(&rows);
            rows[0].meter.observe(
                PowerReadingV2 {
                    sample: (boot << 32) | tick,
                    milliwatts: 350_000,
                },
                now + Duration::from_secs(seconds),
            );
            reboot_event(before, delta_boot_id(&rows))
        };
        assert_eq!(observe(1516647, 42, 0), None);
        assert_eq!(observe(1516647, 42, 5), None);
        assert_eq!(observe(1516647, 43, 6), None);
        assert_eq!(
            observe(1055520, 0, 7).as_deref(),
            Some("delta reboot detected · 1516647 → 1055520")
        );
        assert_eq!(observe(1055520, 1, 8), None);
        rows[0].name = "alpha";
        assert_eq!(delta_boot_id(&rows), None);
    }

    #[test]
    fn terminal_palette_respects_program_and_color_capabilities() {
        let term = "xterm-256color";
        assert_eq!(Palette::select("vscode", "", term), Palette::RGB);
        assert_eq!(
            Palette::select("Apple_Terminal", "truecolor", term),
            Palette::INDEXED
        );
        assert_eq!(Palette::select("", "truecolor", term), Palette::RGB);
        assert_eq!(Palette::select("", "24bit", term), Palette::RGB);
        assert_eq!(Palette::select("", "", "xterm-direct"), Palette::RGB);
        assert_eq!(Palette::select("", "", term), Palette::INDEXED);
        assert_eq!(Palette::select("", "", "vt100"), Palette::BASIC);
    }

    #[test]
    fn held_samples_expire_and_new_samples_restore_liveness_even_at_constant_power() {
        let start = Instant::now();
        let later = start + Duration::from_secs(3);
        let mut meter = Meter::default();
        let reading = PowerReadingV2 {
            sample: 1,
            milliwatts: 420000,
        };
        meter.observe(reading, start);
        meter.observe(reading, later);
        assert!(!meter.fresh(later));
        assert_eq!(meter.history, [420000]);
        meter.observe(
            PowerReadingV2 {
                sample: 2,
                ..reading
            },
            later,
        );
        assert!(meter.fresh(later));
        assert_eq!(meter.history, [420000, 420000]);
    }

    #[test]
    fn version_locks_follow_selection_and_fit_the_footer() {
        let mut row = Row {
            name: "alpha",
            version: Some(1),
            stopped: false,
            meter: Meter::default(),
        };
        for (version, locked, enabled, label) in [
            (1, 'd', 'u', "D Downgrade (locked)"),
            (2, 'u', 'd', "U Upgrade (locked)"),
        ] {
            row.version = Some(version);
            assert_eq!(row.action(locked), None);
            assert!(row.action(enabled).is_some());
            for width in [60, 92] {
                let footer = row.controls(width, Palette::RGB.muted);
                assert!(footer.to_string().contains(label));
                assert!(footer.width() <= width as usize);
                assert_eq!(footer.height(), if width == 60 { 2 } else { 1 });
            }
        }
        row.version = None;
        assert!(row.action('d').is_none() && row.action('u').is_none());
    }

    #[test]
    fn history_keeps_only_recent_samples() {
        let mut meter = Meter::default();
        for n in 0..=HISTORY {
            meter.observe(
                PowerReadingV2 {
                    sample: n as u64,
                    milliwatts: n as u32,
                },
                Instant::now(),
            );
        }
        assert_eq!(meter.history.len(), HISTORY);
        assert_eq!(meter.history[0], 1);
        assert_eq!(number(1_005_000), "1,005,000");
    }
}
