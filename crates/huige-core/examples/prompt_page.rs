//! Synthetic local replay. Uses only a temporary database (~43 MB).
use huige_core::{
    storyboard::Storyboard,
    sync::{Origin, Store},
};
use std::{fs, io::Result, time::Instant};

fn main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("synthetic.sqlite");
    let mut store = Store::open(&path)?;
    let mut board = Storyboard::default();
    board.add_scene()?;
    let note = "景".repeat(8000);
    for panel in 0..8 {
        if panel > 0 {
            board.add_panel(0)?;
        }
        board.set_note(0, panel, note.clone())?;
    }
    for version in 0..128 {
        board.set_note(0, 0, version.to_string())?;
        store.replace_board(version, board.clone(), Origin::Gui)?;
    }
    drop(store);
    let store = Store::open(&path)?;
    let start = Instant::now();
    // Full events() intentionally returns all board data. Its prompt-only
    // projection should not need to retain the boards in memory.
    let full = std::env::args().nth(1).as_deref() == Some("--full");
    let rows = if full {
        let page = store.events(0)?;
        assert_eq!(page.len(), 128);
        page.last().unwrap().version
    } else {
        let page = store.prompt_changes(0)?;
        assert!(page.events.is_empty() && !page.has_more && !page.reset);
        page.next_version
    };
    let elapsed = start.elapsed();
    assert_eq!(rows, 128);
    let bytes = fs::metadata(path)?.len();
    println!("full={full} events=128 panels=8 bytes={bytes} elapsed={elapsed:?}");
    #[cfg(target_os = "linux")]
    if let Ok(info) = fs::read_to_string("/proc/self/status") {
        for line in info.lines().filter(|s| s.starts_with("VmHWM:")) {
            println!("{line}");
        }
    }
    Ok(())
}
