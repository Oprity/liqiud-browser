//! Liqiud command-line browser.
//!
//! ```text
//! liqiud example.com            # read a page
//! liqiud rust web browser       # Google search (falls back if needed)
//! liqiud search servo --engine brave
//! liqiud                        # interactive REPL
//! ```

use clap::{Parser, Subcommand};
use liqiud::addr::Engine;
use liqiud::browser::Browser;
use liqiud::html::Page;
use liqiud::search::{SearchOutcome, search};
use std::io::{BufRead, Write};
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(
    name = "liqiud",
    version,
    about = "A small web browser written entirely in Rust"
)]
struct Cli {
    /// Address, URL or search query. Omit to start the interactive REPL.
    address: Option<String>,

    /// Search engine for bare queries (default: google).
    #[arg(long, value_parser = parse_engine, default_value = "google")]
    engine: Engine,

    /// Render the page as Markdown instead of plain text.
    #[arg(long)]
    markdown: bool,

    /// Print JSON instead of human-readable output.
    #[arg(long)]
    json: bool,

    /// Only print the page's links.
    #[arg(long)]
    links_only: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Search the web.
    Search {
        /// The search query.
        query: Vec<String>,

        /// Search engine (default: google).
        #[arg(long, value_parser = parse_engine)]
        engine: Option<Engine>,

        /// Fetch and print the Nth result (1-based).
        #[arg(long)]
        visit: Option<usize>,

        /// Print JSON instead of human-readable output.
        #[arg(long)]
        json: bool,
    },
    /// Render a page with the pure-Rust engine and print the layout
    /// tree (boxes, positions, text runs) instead of reading it.
    Render {
        /// The URL to render.
        url: String,
    },
}

fn parse_engine(s: &str) -> Result<Engine, String> {
    Engine::parse(s)
        .ok_or_else(|| format!("unknown engine {s:?} (google, brave, bing, duckduckgo)"))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("liqiud: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<()> {
    if let Some(Command::Render { url }) = &cli.command {
        let page = liqiud::engine::load(url)?;
        let styles = liqiud::engine::compute_styles(&page.dom, &page.css, 1100.0);
        let layout = liqiud::engine::layout_document(
            &page.dom,
            &styles,
            1100.0,
            &liqiud::engine::layout::ApproxMeasurer,
        );
        println!(
            "{} — {} ({} CSS rules, {} images)",
            page.title,
            page.url,
            page.css.rules.len(),
            page.images.len()
        );
        println!("layout: {} x {} px", layout.width, layout.height);
        print_layout(&layout.root, 0);
        return Ok(());
    }
    if let Some(Command::Search {
        query,
        engine,
        visit,
        json,
    }) = cli.command
    {
        let engine = engine.unwrap_or(cli.engine);
        let outcome = search(&query.join(" "), engine)?;
        if json {
            println!("{}", serde_json::to_string_pretty(&outcome)?);
        } else {
            print!("{}", outcome.render());
        }
        if let Some(n) = visit {
            let result = outcome
                .results
                .get(n.saturating_sub(1))
                .ok_or_else(|| anyhow::anyhow!("no result #{n}"))?;
            let mut browser = Browser::new();
            let page = browser.visit(&result.visit_url)?;
            print_page(&page, false, cli.links_only);
        }
        return Ok(());
    }

    match cli.address {
        None => repl(cli.engine),
        Some(address) => {
            let mut browser = Browser::new();
            let (resolved, page) = browser.visit_input(&address, cli.engine)?;
            if cli.json {
                println!("{}", serde_json::to_string_pretty(&page)?);
            } else if resolved.is_search {
                // The address bar resolved to a search URL; show the
                // structured results instead of the JS shell.
                let outcome = search(resolved.query.as_deref().unwrap_or_default(), cli.engine)?;
                print!("{}", outcome.render());
            } else {
                print_page(&page, cli.markdown, cli.links_only);
            }
            Ok(())
        }
    }
}

fn print_layout(box_: &liqiud::engine::layout::LayoutBox, depth: usize) {
    let indent = "  ".repeat(depth);
    let text: Vec<&str> = box_.text_runs.iter().map(|r| r.text.as_str()).collect();
    println!(
        "{indent}{} x={:.0} y={:.0} w={:.0} h={:.0} display={} runs={} {}",
        box_.tag,
        box_.x,
        box_.y,
        box_.width,
        box_.height,
        box_.style.display,
        box_.text_runs.len(),
        text.join(" ").chars().take(60).collect::<String>()
    );
    for child in &box_.children {
        print_layout(child, depth + 1);
    }
}

fn print_page(page: &Page, markdown: bool, links_only: bool) {
    if links_only {
        for (i, link) in page.links.iter().enumerate() {
            println!("{}. {} — {}", i + 1, link.text, link.url);
        }
        return;
    }
    println!(
        "{}",
        if markdown {
            page.to_markdown()
        } else {
            page.to_text()
        }
    );
    if !page.links.is_empty() {
        println!("\nLinks ({}):", page.links.len());
        for (i, link) in page.links.iter().enumerate() {
            println!("{}. {} — {}", i + 1, link.text, link.url);
        }
    }
    if !page.images.is_empty() {
        println!("\nImages ({}):", page.images.len());
        for image in &page.images {
            println!("- {}: {}", image.alt, image.src);
        }
    }
}

fn repl(default_engine: Engine) -> anyhow::Result<()> {
    let mut browser = Browser::new();
    let mut engine = default_engine;
    println!("Liqiud — type a URL or search query, `help` for commands, `quit` to exit.");
    let stdin = std::io::stdin();
    loop {
        print!("liqiud> ");
        std::io::stdout().flush().ok();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line)? == 0 {
            break; // EOF
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Err(e) = repl_command(line, &mut browser, &mut engine) {
            eprintln!("liqiud: {e:#}");
        }
    }
    Ok(())
}

fn repl_command(line: &str, browser: &mut Browser, engine: &mut Engine) -> anyhow::Result<()> {
    let (cmd, rest) = line
        .split_once(' ')
        .map_or((line, ""), |(c, r)| (c, r.trim()));
    match cmd {
        "quit" | "exit" | "q" => std::process::exit(0),
        "help" => {
            println!(
                "go <address|query>   visit a URL or search\nsearch <query>       search the web\nback / forward       navigate history\nreload               re-fetch current page\nlinks                list current page links\nopen <n>             visit link #n of the current page\nengine <name>        google | brave | bing | duckduckgo\nquit                 exit"
            );
        }
        "back" => match browser.back() {
            Some(page) => print_page(&page, false, false),
            None => println!("(no earlier page)"),
        },
        "forward" => match browser.forward() {
            Some(page) => print_page(&page, false, false),
            None => println!("(no later page)"),
        },
        "reload" => print_page(&browser.reload()?, false, false),
        "links" => match browser.current() {
            Some(entry) => {
                // Links live on the cached page; re-fetch cheaply from cache.
                println!("current: {} ({})", entry.url, entry.title);
            }
            None => println!("(no page yet)"),
        },
        "engine" => match Engine::parse(rest) {
            Some(e) => {
                *engine = e;
                println!("search engine: {}", e.name());
            }
            None => println!("unknown engine {rest:?} (google, brave, bing, duckduckgo)"),
        },
        "search" if !rest.is_empty() => {
            let outcome = search(rest, *engine)?;
            print!("{}", outcome.render());
        }
        "go" | "open" if rest.starts_with(|c: char| c.is_ascii_digit()) => {
            let n: usize = rest
                .parse()
                .map_err(|_| anyhow::anyhow!("usage: open <number>"))?;
            // Re-visit the last page from history cache is not enough
            // here; fetch the current page's links fresh.
            let url = browser
                .current_url()
                .map(str::to_string)
                .ok_or_else(|| anyhow::anyhow!("no page yet"))?;
            let page = browser.visit(&url)?;
            let link = page
                .links
                .get(n.saturating_sub(1))
                .ok_or_else(|| anyhow::anyhow!("no link #{n}"))?;
            let page = browser.visit(&link.url)?;
            print_page(&page, false, false);
        }
        "go" if !rest.is_empty() => {
            let (resolved, page) = browser.visit_input(rest, *engine)?;
            if resolved.is_search {
                let outcome = search(resolved.query.as_deref().unwrap_or_default(), *engine)?;
                print!("{}", outcome.render());
            } else {
                print_page(&page, false, false);
            }
        }
        _ => {
            // Bare input: URL or search query.
            let (resolved, page) = browser.visit_input(line, *engine)?;
            if resolved.is_search {
                let outcome = search(resolved.query.as_deref().unwrap_or_default(), *engine)?;
                print!("{}", outcome.render());
            } else {
                print_page(&page, false, false);
            }
        }
    }
    Ok(())
}

// Keep SearchOutcome import used on non-search paths.
#[allow(dead_code)]
fn _unused(_: SearchOutcome) {}
