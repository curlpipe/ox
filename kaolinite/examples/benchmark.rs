use kaolinite::{Document, Loc, Size, event::Event};
use std::error::Error;
use std::fs::{self, File};
use std::hint::black_box;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const VIEWPORT: Size = Size { w: 100, h: 40 };
const FIXTURE_LINES: usize = 300_000;
const MAX_PAGES: usize = 256;
const EDIT_REPETITIONS: usize = 200;
const OPEN_REPETITIONS: usize = 7;
const PASTE: &str = "A longer piece of text with Unicode: café, 日本語, and a tab\t.";
const USAGE: &str = "Usage: cargo run -p kaolinite --release --example benchmark -- [FILE]";

fn print_median(name: &str, mut durations: Vec<Duration>) {
    durations.sort_unstable();
    let lower = durations[(durations.len() - 1) / 2];
    let upper = durations[durations.len() / 2];
    let median_micros = (lower.as_secs_f64() + upper.as_secs_f64()) * 500_000.0;
    if median_micros == 0.0 {
        println!("{name:<24} {:>14}", "Below timer resolution");
    } else {
        println!("{name:<24} {median_micros:>14.3}");
    }
}

struct Fixture {
    directory: PathBuf,
    path: PathBuf,
}

impl Fixture {
    fn generate() -> io::Result<Self> {
        let directory =
            std::env::temp_dir().join(format!("kaolinite-benchmark-{}", std::process::id()));
        fs::create_dir(&directory)?;
        let fixture = Self {
            path: directory.join("fixture.txt"),
            directory,
        };
        let mut file = BufWriter::new(File::create(&fixture.path)?);
        for line in 0..FIXTURE_LINES {
            writeln!(
                file,
                "{line:06}\tThe quick brown fox jumps over the lazy dog. Café and 日本語."
            )?;
        }
        file.flush()?;
        Ok(fixture)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.directory);
    }
}

fn timed<T>(operation: impl FnOnce() -> T) -> (T, Duration) {
    let start = Instant::now();
    let result = black_box(operation());
    (result, start.elapsed())
}

fn run(path: &Path) -> Result<(), Box<dyn Error>> {
    let bytes = fs::metadata(path)?.len();
    let path = path
        .to_str()
        .ok_or("Document::open requires a UTF-8 path")?;
    println!("{path} ({:.2} MiB)", bytes as f64 / 1_048_576.0);
    println!("{:<24} {:>14}", "Operation", "Median µs/op");

    let mut opens = Vec::with_capacity(OPEN_REPETITIONS);
    let mut first_views = Vec::with_capacity(OPEN_REPETITIONS);
    let mut ready = Vec::with_capacity(OPEN_REPETITIONS);
    for _ in 0..OPEN_REPETITIONS {
        let (document, elapsed) = timed(|| Document::open(VIEWPORT, path));
        let mut document = document?;
        opens.push(elapsed);
        let (_, first_view) = timed(|| document.load_to(VIEWPORT.h));
        first_views.push(first_view);
        ready.push(elapsed + first_view);
    }
    print_median("Open file", opens);
    print_median("Load first viewport", first_views);
    print_median("Open + first viewport", ready);

    let mut document = Document::open(VIEWPORT, path)?;
    document.load_to(VIEWPORT.h);

    // Include only page moves that advance by a full viewport.
    let pages = (document.len_lines().saturating_sub(1) / VIEWPORT.h).min(MAX_PAGES);
    if pages > 0 {
        for (name, advance) in [
            (
                "Page down (load lines)",
                Document::move_page_down as fn(&mut Document),
            ),
            ("Page up (cached)", Document::move_page_up),
            ("Page down (cached)", Document::move_page_down),
        ] {
            let durations = (0..pages)
                .map(|_| timed(|| advance(black_box(&mut document))).1)
                .collect();
            print_median(name, durations);
        }
    }

    let has_lines = document.len_lines() > 0;
    drop(document);

    // Fresh document keeps edit and history timings independent of the paging cache.
    if has_lines {
        let mut document = Document::open(VIEWPORT, path)?;
        document.load_to(VIEWPORT.h);
        let loc = Loc::at(0, 0);
        let delete_paste = Event::Delete(loc, PASTE.into());
        let paste = Event::Insert(loc, PASTE.into());
        let insert = Event::Insert(loc, "x".into());
        let delete = Event::Delete(loc, "x".into());
        let names = [
            "Insert character",
            "Delete character",
            "Paste short text",
            "Delete pasted text",
            "Commit edit",
            "Undo committed edit",
            "Redo committed edit",
        ];
        let mut durations = names.map(|_| Vec::with_capacity(EDIT_REPETITIONS));
        document.commit();
        let original_chars = document.file.len_chars();
        for _ in 0..EDIT_REPETITIONS {
            for (event, measurements) in [&insert, &delete, &paste, &delete_paste]
                .into_iter()
                .zip(&mut durations)
            {
                let event = event.clone();
                let (result, elapsed) = timed(|| document.exe(event));
                result?;
                measurements.push(elapsed);
            }
            document.exe(insert.clone())?;
            durations[4].push(timed(|| document.commit()).1);
            let (result, elapsed) = timed(|| document.undo());
            result?;
            durations[5].push(elapsed);
            assert_eq!(document.file.len_chars(), original_chars);
            let (result, elapsed) = timed(|| document.redo());
            result?;
            durations[6].push(elapsed);
            assert_eq!(document.file.len_chars(), original_chars + 1);
            document.exe(delete.clone())?;
            document.commit();
        }
        for (name, measurements) in names.into_iter().zip(durations) {
            print_median(name, measurements);
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let Some(arg) = args.next() else {
        return run(&Fixture::generate()?.path);
    };
    match arg.to_str() {
        Some("-h" | "--help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some(option) if option.starts_with('-') => {
            Err(format!("Unknown option {option}\n{USAGE}").into())
        }
        _ if args.next().is_none() => run(Path::new(&arg)),
        _ => Err(USAGE.into()),
    }
}
