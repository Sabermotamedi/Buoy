//! Full-screen terminal UI (htop-style): `healthchecker ui`.

mod app;
mod views;

use crate::config::Settings;
use app::App;
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use crossterm::execute;
use std::time::Duration;

pub async fn run(settings: Settings) -> anyhow::Result<()> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(settings, tx);
    app.start_background();

    // ratatui::init enables raw mode + alternate screen and installs a panic hook that restores the terminal.
    let mut terminal = ratatui::init();
    execute!(std::io::stdout(), EnableMouseCapture)?;
    let result = (|| -> anyhow::Result<()> {
        while !app.quit {
            app::drain(&mut app, &mut rx);
            app.reload_files();
            terminal.draw(|f| views::draw(f, &app))?;
            // Wait for input briefly; background data arrives via the channel meanwhile.
            if tokio::task::block_in_place(|| event::poll(Duration::from_millis(250)))? {
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => app.on_key(key),
                    Event::Mouse(mouse) => app.on_mouse(mouse),
                    _ => {}
                }
            }
        }
        Ok(())
    })();
    let _ = execute!(std::io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

/// Diagnostic: render every tab once into a text buffer (no terminal needed).
pub async fn snapshot(settings: Settings, width: u16, height: u16) -> anyhow::Result<()> {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(settings, tx);
    app.start_background();
    tokio::time::sleep(Duration::from_secs(6)).await; // let host + container data arrive
    app::drain(&mut app, &mut rx);

    let mut terminal = Terminal::new(TestBackend::new(width, height))?;
    for tab in 0..app::TABS.len() {
        app.tab = tab;
        terminal.draw(|f| views::draw(f, &app))?;
        println!("===== TAB {} =====", tab + 1);
        let buf = terminal.backend().buffer();
        for y in 0..height {
            let line: String = (0..width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect();
            println!("{}", line.trim_end());
        }
    }
    Ok(())
}
