//! The command line: arguments in, output and exit code out.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{ArgAction, Args, CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use serde::Serialize;

use crate::app;
use crate::banner::{self, Shown};
use crate::culprit::Known;
use crate::journal::{Journal, Log};
use crate::kernel::{self, Mac, effective_user};
use crate::list::list;
use crate::never::Never;
use crate::notice::{FORBIDDEN, UNDECIDED, Way, introduce, objection};
use crate::service::{Place, has_administrator};
use crate::settings::{Choice, End, Limits, Loaded, Options, Problem as Wrong};
use crate::system::{System, Table};
use crate::text::{Number, clean, length, many, percent};
use crate::watch::{self, Order, Using, watch};

const NAME: &str = "fileguard";
const TOP: usize = 20;

const HELP: &str = "\
Examples:
  fileguard                          who has how many files open
  sudo fileguard                     the same for all users and the system
  fileguard watch                    guard in this terminal
  fileguard on                       guard from now on and after each login
  sudo fileguard on                  the same, and see the files of the system

Exit codes:
  0    success. For status: the guard is running
  1    something failed. For status: the guard is off, or its settings are wrong
  2    wrong usage
  129  watch was stopped by a hangup
  130  watch was stopped by Ctrl-C
  143  watch was stopped by a termination signal";

const LIST_HELP: &str = "\
A file that two processes share is counted for both, so the sum can be higher
than the number of files that are open. Sockets, pipes and the like count too.

--json prints one document:
  open, limit         the table of open files of the whole system
  processes           pid, parent, user, files, name, application and path of
                      each, the most files first. application is the program it
                      works for, or null. path is null when it is not known
  left_out            processes that --all would add, and left_out_files the
                      number of their files
  not_counted         processes of the system and of other users, whose files
                      only an administrator may see
  not_counted_files   how many open files are theirs, at least";

const WATCH_HELP: &str = "\
A limit is a share of all files that the system can have open, such as 20%, or
a number of files. What auto means depends on the Mac: for --warn 20%, and at
least 12,000 files or half of all; for --least 5%, and at least 4,000 files or
10% of all; for --end a third of the way from --warn to a full table. --end has
to be at least twice --least above --warn. An option wins over the settings file.

Changed settings are used within a few seconds. Without --log it writes to this
terminal and does not start with wrong settings. With --log, as fileguard on uses
it, it then warns and ends nothing.

One culprit is ended at a time: what took the most files in the last hour. It
gets SIGTERM, and SIGKILL when it is still there after half of the time in which
the table would be full, at most ten seconds. These are never ended: programs of
the system, fileguard itself, the terminal it runs in, what never names, and
what cannot be identified.";

const STATUS_HELP: &str = "\
--json prints one document:
  running         whether the guard is running
  pid             its process, or null
  open, limit     the table of open files of the whole system
  warn, end       the limits as numbers of files, as the running guard uses them.
                  end is null when it is off
  least           what a program must have taken to be ended
  never           each entry with the number of running processes it means. None
                  is no problem: the program may start later
  unidentified    processes whose file is gone. They are never ended either
  settings, log   the files it uses
  problems        what is wrong, empty when all is well";

#[derive(Parser)]
#[command(
    name = NAME,
    version,
    about,
    after_help = HELP,
    args_conflicts_with_subcommands = true,
    max_term_width = 100
)]
struct Arguments {
    #[command(subcommand)]
    command: Option<Action>,
    #[command(flatten)]
    list: ListArguments,
}

#[derive(Subcommand)]
enum Action {
    /// Show who has how many files open
    #[command(after_help = LIST_HELP)]
    List(ListArguments),
    /// Guard in this terminal until it is stopped
    #[command(after_help = WATCH_HELP)]
    Watch(WatchArguments),
    /// Turn the guard on, now and after each login
    On(SwitchArguments),
    /// Turn the guard off. Settings and log stay
    Off(SwitchArguments),
    /// Show whether the guard is running and with which limits
    #[command(after_help = STATUS_HELP)]
    Status {
        /// Print one JSON document
        #[arg(long)]
        json: bool,
    },
    /// Print a completion script
    Completions { shell: Shell },
    /// Print the manual page
    Man,
    /// Show one notification. For the application that fileguard on makes
    #[command(hide = true)]
    Notice {
        #[arg(long, default_value_t = 10)]
        wait: u64,
        /// With a sound
        #[arg(long)]
        loud: bool,
        /// Only tell whether it would be shown
        #[arg(long, conflicts_with_all = ["title", "text"])]
        check: bool,
        #[arg(required_unless_present = "check")]
        title: Option<String>,
        #[arg(required_unless_present = "check")]
        text: Option<String>,
    },
}

#[derive(Args)]
struct ListArguments {
    /// Show this many processes [default: 20]
    #[arg(short = 'n', long, value_name = "NUMBER", conflicts_with = "all")]
    top: Option<usize>,
    /// Show all processes
    #[arg(long)]
    all: bool,
    /// Print one JSON document
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct WatchArguments {
    /// Warn from this many open files, or auto [default: auto]
    #[arg(long, value_name = "LIMIT")]
    warn: Option<Choice>,
    /// End a program from this many open files, auto or off [default: off]
    #[arg(long, value_name = "LIMIT")]
    end: Option<End>,
    /// Leave a program alone that took fewer files, or auto [default: auto]
    #[arg(long, value_name = "LIMIT")]
    least: Option<Choice>,
    /// Never end this program, application or path. Can be given more than once
    #[arg(long, value_name = "NAME", action = ArgAction::Append)]
    never: Vec<String>,
    /// Show notifications: on, off, or a program that gets title and text [default: on]
    #[arg(long, value_name = "WAY")]
    notify: Option<Way>,
    /// Read the settings from this file
    #[arg(long, value_name = "FILE")]
    settings: Option<PathBuf>,
    /// Write to this file and not to the terminal
    #[arg(long, value_name = "FILE")]
    log: Option<PathBuf>,
}

#[derive(Args)]
struct SwitchArguments {
    /// Only show what would be done
    #[arg(long)]
    dry_run: bool,
}

#[derive(Serialize)]
struct Status {
    running: bool,
    pid: Option<i32>,
    open: u64,
    limit: u64,
    warn: u64,
    end: Option<u64>,
    least: u64,
    never: Vec<Entry>,
    unidentified: usize,
    settings: String,
    log: String,
    problems: Vec<String>,
}

#[derive(Serialize)]
struct Entry {
    entry: String,
    processes: usize,
}

type Failure = Box<dyn std::error::Error>;

pub fn main() -> ExitCode {
    let arguments = match Arguments::try_parse() {
        Ok(arguments) => arguments,
        Err(error) => {
            let code = error.exit_code();
            return match error.print() {
                Err(error) if error.kind() != io::ErrorKind::BrokenPipe => ExitCode::FAILURE,
                _ => ExitCode::from(u8::try_from(code).unwrap_or(1)),
            };
        }
    };
    match run(arguments) {
        Ok(code) => ExitCode::from(code),
        Err(error) if is_closed(&*error) => ExitCode::SUCCESS,
        Err(error) => {
            _ = writeln!(io::stderr(), "{NAME}: {error}");
            ExitCode::FAILURE
        }
    }
}

fn is_closed(error: &(dyn std::error::Error + 'static)) -> bool {
    let error = match error.downcast_ref() {
        Some(watch::Problem::Output(error)) => Some(error),
        _ => error.downcast_ref::<io::Error>(),
    };
    error.is_some_and(|error| error.kind() == io::ErrorKind::BrokenPipe)
}

fn run(arguments: Arguments) -> Result<u8, Failure> {
    match arguments.command.unwrap_or(Action::List(arguments.list)) {
        Action::List(arguments) => show_list(&arguments),
        Action::Watch(arguments) => start_watch(&arguments),
        Action::On(arguments) => turn_on(&arguments),
        Action::Off(arguments) => turn_off(&arguments),
        Action::Status { json } => show_status(json),
        Action::Completions { shell } => {
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Arguments::command(), NAME, &mut script);
            print(&script)
        }
        Action::Man => {
            let mut page = Vec::new();
            clap_mangen::Man::new(Arguments::command()).render(&mut page)?;
            print(&page)
        }
        Action::Notice {
            wait,
            loud,
            title,
            text,
            ..
        } => {
            let patience = Duration::from_secs(wait);
            let shown = match (title, text) {
                (Some(title), Some(text)) => banner::show(&title, &text, loud, patience)?,
                _ => banner::is_allowed(patience)?,
            };
            Ok(match shown {
                Shown::Yes => 0,
                Shown::Failed => 1,
                Shown::Undecided => UNDECIDED,
                Shown::Forbidden => FORBIDDEN,
            })
        }
    }
}

fn print(text: &[u8]) -> Result<u8, Failure> {
    let mut out = io::stdout().lock();
    out.write_all(text)?;
    out.flush()?;
    Ok(0)
}

fn place() -> Result<Place, Failure> {
    Ok(Place::of(effective_user(), |name| std::env::var_os(name))?)
}

fn read_table() -> Result<Table, Failure> {
    kernel::table().map_err(|error| format!("cannot read the table of open files: {error}").into())
}

fn show_list(arguments: &ListArguments) -> Result<u8, Failure> {
    let mut mac = Mac::new()?;
    let table = read_table()?;
    let top = (!arguments.all).then_some(arguments.top.unwrap_or(TOP));
    let listing = list(&mut mac, table, top);
    if arguments.json {
        print(format!("{}\n", serde_json::to_string(&listing)?).as_bytes())
    } else {
        print(listing.text().as_bytes())
    }
}

fn start_watch(arguments: &WatchArguments) -> Result<u8, Failure> {
    let source = match arguments.settings.clone() {
        Some(source) => source,
        None => place()?.settings,
    };
    let shown = clean(&source.to_string_lossy());
    let table = read_table()?;
    let options = Options {
        warn: arguments.warn,
        end: arguments.end,
        least: arguments.least,
        notify: arguments.notify.clone(),
        never: arguments.never.clone(),
    };
    let home = home();
    let mut loaded = Loaded::from(&source, &options, table, home.as_deref());
    if let (Some(problem), None) = (&loaded.problem, &arguments.log) {
        return Err(match problem {
            Wrong::Limits(_) | Wrong::Never(_) => problem.to_string().into(),
            _ => format!("{shown}: {problem}").into(),
        });
    }
    let journal = match &arguments.log {
        Some(log) => Journal::Log(Log::open(log)?),
        None => Journal::Output(io::stdout()),
    };
    let application = place().ok().map(|place| place.application);
    if let (Some(application), Some(_)) = (&application, &arguments.log)
        && application.exists()
        && let Err(error) = app::make(application, &std::env::current_exe()?)
    {
        let remark = format!("notifications come from another program: {error}");
        loaded.remarks.push(remark);
    }
    let signal = watch(
        Order {
            loaded,
            source,
            options,
            home,
            application,
            log: arguments.log.clone(),
        },
        journal,
    )?;
    Ok(128 + signal)
}

/// Where the links of this user are. The administrator has none.
fn home() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.filter(|home| effective_user() != 0 && home.is_absolute())
}

fn turn_on(arguments: &SwitchArguments) -> Result<u8, Failure> {
    let place = place()?;
    let (agent, settings, log) = (
        clean(&place.agent.to_string_lossy()),
        clean(&place.settings.to_string_lossy()),
        clean(&place.log.to_string_lossy()),
    );
    if arguments.dry_run {
        return print(
            format!(
                "would make {}\nwould write {agent} and start it\nsettings {settings}\nlog      {log}\n",
                clean(&place.application.to_string_lossy())
            )
                .as_bytes(),
        );
    }
    let program = std::path::absolute(std::env::current_exe()?)?;
    if let Err(error) = app::make(&place.application, &program) {
        writeln!(
            io::stderr(),
            "{NAME}: notifications come from another program: {error}"
        )?;
    }
    let pid = place.turn_on(&program)?;
    let table = read_table()?;
    let loaded = Loaded::from(
        &place.settings,
        &Options::default(),
        table,
        home().as_deref(),
    );
    let shows = loaded.settings.notify == Way::Screen;
    if shows && app::is_ready(&place.application) {
        let from = Number(loaded.settings.limits(table.limit).warn);
        let text = format!("It warns from {from} open files.");
        if let Err(error) = introduce(&place.application, "The guard is on", &text) {
            writeln!(io::stderr(), "{NAME}: no notification now: {error}")?;
        }
    }
    let asks = if shows {
        "macOS asks once whether fileguard may show notifications\n"
    } else {
        ""
    };
    print(format!("on, as process {pid}\nsettings {settings}\nlog      {log}\n{asks}").as_bytes())
}

fn turn_off(arguments: &SwitchArguments) -> Result<u8, Failure> {
    let place = place()?;
    if arguments.dry_run {
        let agent = clean(&place.agent.to_string_lossy());
        return print(
            format!(
                "would stop the guard\nwould remove {agent}\nwould remove {}\n{}",
                clean(&place.application.to_string_lossy()),
                place.copy.as_ref().map_or_else(String::new, |copy| format!(
                    "would remove {}\n",
                    clean(&copy.to_string_lossy())
                ))
            )
            .as_bytes(),
        );
    }
    let text = if place.turn_off()? {
        format!(
            "off. These stay:\nsettings {}\nlog      {}\n",
            clean(&place.settings.to_string_lossy()),
            clean(&place.log.to_string_lossy())
        )
    } else {
        "it was off already\n".into()
    };
    print(text.as_bytes())
}

fn show_status(json: bool) -> Result<u8, Failure> {
    let place = place()?;
    let mut mac = Mac::new()?;
    let table = read_table()?;
    let mut problems = Vec::new();
    let pid = place.running_now().unwrap_or_else(|error| {
        problems.push(format!("cannot read the log: {error}"));
        None
    });
    if pid.is_none() {
        problems.push("the guard is off: fileguard on starts it".into());
    }
    let loaded = Loaded::from(
        &place.settings,
        &Options::default(),
        table,
        home().as_deref(),
    );
    match &loaded.problem {
        Some(problem) => problems.push(format!(
            "the settings are wrong, so nothing is ended: {problem}"
        )),
        None => problems.extend(loaded.remarks.iter().cloned()),
    }
    let Limits { warn, end, least } = loaded.settings.limits(table.limit);
    let written = Using {
        pid: pid.unwrap_or(0),
        warn,
        end,
        least,
        never: loaded.settings.never.clone(),
    };
    let using = pid.and_then(|pid| Using::read(&place.log, pid));
    if pid.is_some() {
        match &using {
            None => problems.push("it cannot be told which settings the guard uses".into()),
            Some(using) if *using != written && loaded.problem.is_none() => {
                problems.push("the guard does not use the changed settings yet".into());
            }
            Some(_) => {}
        }
        if loaded.settings.notify == Way::Screen
            && let Some(objection) = objection(&place.application)
        {
            problems.push(objection.into());
        }
    }
    let using = using.unwrap_or(written);
    let never = Never::new(&using.never, home().as_deref());
    let (never, unidentified) = meant(&mut mac, &using.never, &never);
    let status = Status {
        running: pid.is_some(),
        pid,
        open: table.open,
        limit: table.limit,
        warn: using.warn,
        end: using.end,
        least: using.least,
        never,
        unidentified,
        settings: place.settings.to_string_lossy().into_owned(),
        log: place.log.to_string_lossy().into_owned(),
        problems,
    };
    if json {
        print(format!("{}\n", serde_json::to_string(&status)?).as_bytes())?;
    } else {
        print(status.text().as_bytes())?;
    }
    Ok(u8::from(!status.problems.is_empty()))
}

/// How many processes each entry means now, and how many of this user have no file any more.
fn meant(mac: &mut Mac, entries: &[String], never: &Never) -> (Vec<Entry>, usize) {
    let mut counts = vec![0; entries.len()];
    let mut unidentified = 0;
    let mut known = Known::default();
    for process in mac.processes() {
        let listed = known.listed(&process, never, mac);
        if listed.is_empty() && process.files.is_some() && mac.path(process.pid).is_none() {
            unidentified += 1;
        }
        for index in listed {
            counts[index] += 1;
        }
    }
    let entries = entries.iter().zip(counts);
    let entries = entries.map(|(entry, processes)| Entry {
        entry: entry.clone(),
        processes,
    });
    (entries.collect(), unidentified)
}

impl Status {
    fn text(&self) -> String {
        let limit = |files: u64| format!("{} ({}%)", Number(files), percent(files, self.limit));
        let guard = self
            .pid
            .map_or_else(|| "off".into(), |pid| format!("on, process {pid}"));
        let mut out = format!(
            "guard        {guard}
open files   {} of {} ({}%)
warns from   {}
ends from    {}
at least     {}
",
            Number(self.open),
            Number(self.limit),
            percent(self.open, self.limit),
            limit(self.warn),
            self.end.map_or_else(|| "off".into(), limit),
            limit(self.least),
        );
        for entry in &self.never {
            let now = match entry.processes {
                0 => "means nothing that runs now".into(),
                count => format!("{} now", many(length(count), "process", "processes")),
            };
            _ = writeln!(out, "never ends   {}, {now}", clean(&entry.entry));
        }
        if self.unidentified > 0 {
            _ = writeln!(
                out,
                "never ends   {} without a file any more",
                many(length(self.unidentified), "process", "processes")
            );
        }
        _ = writeln!(
            out,
            "settings     {}\nlog          {}",
            clean(&self.settings),
            clean(&self.log)
        );
        if effective_user() != 0 && has_administrator() {
            out.push_str("There is also a guard of the administrator: sudo fileguard status\n");
        }
        for problem in &self.problems {
            _ = writeln!(out, "problem      {problem}");
        }
        out
    }
}
