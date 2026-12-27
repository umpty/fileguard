use super::*;
use crate::fake::{Fake, Manner, process};
use crate::settings::Read;

const ME: i32 = 7;

struct Run {
    guard: Guard,
    system: Fake,
    now: Duration,
    lines: Vec<String>,
    notices: Vec<String>,
}

impl Run {
    fn new(settings: &str, running: Vec<Process>) -> Self {
        let mut run = Self {
            guard: Guard::new(Read::text(settings).settings, ME),
            system: Fake::of(running),
            now: Duration::from_secs(1000),
            lines: Vec::new(),
            notices: Vec::new(),
        };
        run.look(0);
        run
    }

    fn look(&mut self, milliseconds: u64) -> Outcome {
        self.now += Duration::from_millis(milliseconds);
        let outcome = self
            .guard
            .look(&mut self.system, self.now, "14:02")
            .unwrap();
        self.lines.extend(outcome.lines.iter().cloned());
        let notice = outcome.notice.as_ref();
        self.notices
            .extend(notice.map(|notice| format!("{} / {}", notice.title, notice.text)));
        outcome
    }

    fn looks(&mut self, count: u32, milliseconds: u64) {
        for _ in 0..count {
            self.look(milliseconds);
        }
    }

    fn said(&self, part: &str) -> usize {
        self.lines.iter().filter(|line| line.contains(part)).count()
    }

    fn signals(&self) -> &[(i32, Signal)] {
        &self.system.signals
    }
}

#[test]
fn warns_once_and_ends_nothing_by_default() {
    let mut run = Run::new("", vec![process(10, 100), process(11, 9000)]);
    assert_eq!(run.lines, [] as [String; 0]);
    run.system.set(10, 90_000);
    run.looks(5, 200);
    assert_eq!(run.signals(), []);
    assert_eq!(run.said("99,000 of 100,000 files are open (99%)"), 1);
    assert_eq!(
        run.said("90,000  10 program10, 89,900 more than at 14:02"),
        1
    );
    assert_eq!(run.notices.len(), 1);
    assert_eq!(
        run.notices[0],
        "program10 opened 89,900 files / 99,000 of 100,000 are in use."
    );
    run.system.set(10, 100);
    let calm = run.look(200);
    assert!(calm.calm);
    assert_eq!(run.said("calm again, 9,100 files are open"), 1);
}

#[test]
fn says_it_again_when_it_grows_and_less_often_when_it_does_not() {
    let mut run = Run::new("", vec![process(10, 100)]);
    run.system.set(10, 20_000);
    run.look(200);
    run.system.set(10, 24_000);
    run.look(200);
    assert_eq!(run.said("files are open"), 1);
    run.system.set(10, 26_000);
    run.look(200);
    assert_eq!(run.said("files are open"), 2);
    assert_eq!(run.notices.len(), 1);
    run.system.set(10, 41_000);
    run.look(200);
    assert_eq!(run.notices.len(), 2);
    let before = run.lines.len();
    run.looks(24 * 3600, 1000);
    let said = (run.lines.len() - before) / 2;
    assert!((24..=32).contains(&said), "{said}");
    assert_eq!(run.notices.len(), 2);
}

#[test]
fn a_slow_leak_is_not_taken_for_normal() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    for minute in 0..45 {
        run.system.set(10, 100 + minute.min(30) * 600);
        run.looks(240, 250);
    }
    assert_eq!(run.lines, [] as [String; 0]);
    run.system.set(10, 22_000);
    run.system.set(11, 19_000);
    run.look(1000);
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
    assert_eq!(run.said("21,900 more than at"), 1);

    let mut run = Run::new("end = 40%", vec![process(10, 18_000), process(11, 100)]);
    for _ in 0..8 {
        run.looks(4, 150_000);
    }
    run.system.set(10, 25_000);
    run.system.set(11, 17_000);
    run.look(1000);
    assert_eq!(
        run.signals(),
        [(11, Signal::Ask)],
        "it was that large all the time"
    );
}

#[test]
fn warns_before_a_virtual_machine_is_ended() {
    for (settings, text) in [
        (
            "end = 40%",
            "If that goes on it is ended, with everything that runs in it.",
        ),
        ("", "25,000 of 100,000 are in use."),
    ] {
        let mut run = Run::new(settings, vec![process(10, 100), process(20, 100)]);
        let machine = "/System/Library/com.apple.Virtualization.VirtualMachine";
        run.system.paths.insert(10, machine.into());
        run.system
            .paths
            .insert(20, "/Applications/Docker.app/x".into());
        run.system.responsible.insert(10, 20);
        run.system.set(10, 24_900);
        run.look(1000);
        assert_eq!(
            run.notices,
            [format!(
                "virtual machine of Docker opened 24,800 files / {text}"
            )]
        );
        assert_eq!(run.said("ending it stops everything that runs in it"), 1);
        run.system.set(10, 50_000);
        run.look(1000);
        run.look(20);
        assert_eq!(
            run.said("gone: 10 virtual machine of Docker"),
            settings.len().min(1)
        );
    }
}

#[test]
fn does_not_flutter_around_the_limit() {
    let mut run = Run::new("", vec![process(10, 100)]);
    for _ in 0..50 {
        run.system.set(10, 20_100);
        run.look(200);
        run.system.set(10, 19_000);
        run.look(200);
    }
    assert_eq!(run.said("files are open"), 1);
}

#[test]
fn asks_first_and_forces_only_what_stays() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 9000)]);
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.set(10, 50_000);
    run.look(200);
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
    run.looks(400, 20);
    assert_eq!(
        run.signals().len(),
        1,
        "it has ten seconds when nothing grows"
    );
    run.looks(120, 20);
    assert_eq!(run.signals(), [(10, Signal::Ask), (10, Signal::Force)]);
    assert_eq!(run.said("asked to end: 10 program10 with 50,000 files"), 1);
    assert_eq!(
        run.said("ending by force: 10 program10 did not end in time"),
        1
    );
    assert_eq!(run.said("gone: 10 program10. 9,000 files are open"), 1);
    assert_eq!(run.said("calm again"), 1);
    assert!(
        run.notices
            .last()
            .unwrap()
            .starts_with("Ended program10 / ")
    );
}

#[test]
fn the_time_to_end_follows_from_the_speed() {
    let mut run = Run::new("end = 40%", vec![process(10, 100)]);
    run.system.manners.insert(10, Manner::IgnoresAsking);
    let mut files = 41_000;
    run.system.set(10, files);
    run.look(1000);
    let mut waited = 0;
    while run.signals().len() == 1 && files < 99_000 {
        files += 1000;
        waited += 20;
        run.system.set(10, files);
        run.look(20);
    }
    assert_eq!(run.signals().last(), Some(&(10, Signal::Force)));
    assert!((200..=700).contains(&waited), "{waited}");
    assert!(files < 75_000, "{files}");
}

#[test]
fn a_full_table_leaves_no_time_to_ask() {
    let mut run = Run::new("end = 40%", vec![process(10, 100)]);
    run.system.set(10, 200_000);
    run.look(200);
    assert_eq!(run.signals(), [(10, Signal::Force)]);
    assert_eq!(
        run.said("ending by force: 10 program10 with 200,000 files"),
        1
    );
}

#[test]
fn ends_no_more_than_needed() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.set(10, 30_000);
    run.system.set(11, 20_000);
    run.look(200);
    for more in 0..20 {
        run.system.set(10, 30_000 + 100 * more);
        run.look(20);
    }
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.set(10, 45_000);
    run.system.set(11, 44_000);
    run.look(1000);
    assert_eq!(run.signals(), [(10, Signal::Ask), (11, Signal::Ask)]);
}

#[test]
fn ends_all_that_fill_the_table_when_there_is_no_time() {
    let some = (10..15).map(|pid| process(pid, 100)).collect();
    let mut run = Run::new("end = 40%", some);
    for pid in 10..14 {
        run.system.set(pid, 24_900);
    }
    run.look(200);
    let forced: Vec<i32> = run.signals().iter().map(|(pid, _)| *pid).collect();
    assert_eq!(forced, [10, 11, 12, 13]);
}

#[test]
fn spares_the_others_when_there_is_time() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.set(10, 25_000);
    run.system.set(11, 22_000);
    run.look(1000);
    run.looks(600, 20);
    assert_eq!(run.signals(), [(10, Signal::Ask), (10, Signal::Force)]);
}

#[test]
fn files_that_are_shared_do_not_count_as_freed() {
    let mut family: Vec<Process> = (10..14).map(|pid| process(pid, 0)).collect();
    family[0].files = Some(100);
    let mut run = Run::new("end = 40%", family);
    for pid in 10..14 {
        run.system.set(pid, 45_000);
        run.system.shared.insert(pid, 45_000);
    }
    run.system.base = 45_000;
    run.look(1000);
    let mut asked: Vec<i32> = run.signals().iter().map(|(pid, _)| *pid).collect();
    asked.sort_unstable();
    assert_eq!(asked, [10, 11, 12, 13]);
}

#[test]
fn what_was_asked_frees_only_what_is_its_own() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.set(10, 45_000);
    run.system.shared.insert(10, 40_000);
    run.system.base = 40_000;
    run.look(1000);
    run.system.set(11, 6000);
    run.look(1000);
    assert!(run.signals().iter().any(|(pid, _)| *pid == 11));
}

#[test]
fn files_that_are_still_closing_are_not_blamed_on_the_next_one() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.set(10, 60_000);
    run.system.set(11, 20_000);
    run.look(1000);
    run.system.base = 60_000;
    run.looks(50, 20);
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
    assert_eq!(run.said("nothing to end"), 0);
    run.looks(150, 20);
    assert_eq!(run.signals().len(), 2, "two seconds are enough");
}

#[test]
fn one_that_does_not_die_does_not_stop_the_guard() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.manners.insert(10, Manner::Lingers);
    run.system.set(10, 88_000);
    run.system.set(11, 11_500);
    run.look(200);
    assert_eq!(run.signals(), [(10, Signal::Force)]);
    run.looks(50, 20);
    assert_eq!(run.signals().len(), 1);
    run.looks(60, 20);
    assert_eq!(run.signals(), [(10, Signal::Force), (11, Signal::Force)]);
}

#[test]
fn one_that_comes_back_is_ended_each_time() {
    let mut run = Run::new("end = 40%", Vec::new());
    for pid in 20..25 {
        let mut again = process(pid, 45_000);
        again.command = "loop".into();
        run.system.running.push(again);
        run.look(200);
        run.look(20);
    }
    assert_eq!(run.signals().len(), 5);
    assert_eq!(run.said("calm again"), 5);
    let last = run.notices.last().unwrap();
    assert!(last.starts_with("Ended loop 5 times / "), "{last}");
    run.system.set(30, 45_000);
    run.look(3_600_000);
    run.look(20);
    let last = run.notices.last().unwrap();
    assert!(last.starts_with("Ended program30 / "), "{last}");
}

#[test]
fn says_so_when_nothing_may_be_ended() {
    let mut root = process(12, 0);
    root.files = None;
    root.users = [0; 3];
    let mut run = Run::new(
        "end = 40%\nnever = program10",
        vec![process(10, 100), root.clone()],
    );
    run.system.base = 45_000;
    run.looks(100, 200);
    assert_eq!(run.signals(), []);
    assert_eq!(
        run.said("nothing to end: no program that may be ended took 5,000 files"),
        1
    );
    assert_eq!(
        run.said(
            "not counted: 1 process of the system and of other users, with at least 45,000 files"
        ),
        1
    );
    assert_eq!(run.said("other users took at least 45,000"), 1);
    assert_eq!(run.said("took the most"), 0);
    assert!(run.notices[0].contains("no program that fileguard may end"));

    let mut run = Run::new("never = program10", vec![process(10, 100), root]);
    run.system.base = 45_000;
    run.look(200);
    assert!(run.notices[0].contains("Not by a program of yours."));

    let mut run = Run::new("end = 40%\nnever = program10", vec![process(10, 100)]);
    run.system.set(10, 60_000);
    run.look(200);
    assert_eq!(run.signals(), []);
    assert_eq!(
        run.said("10 program10 took the most, and it is on the list"),
        1
    );
}

#[test]
fn what_is_exiting_already_is_not_signalled() {
    let mut run = Run::new("end = 40%", vec![process(10, 100)]);
    run.system.set(10, 50_000);
    run.system.running[0].exiting = true;
    run.looks(100, 20);
    assert_eq!(run.signals(), []);
}

#[test]
fn what_was_asked_counts_with_the_files_it_has_by_now() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.set(10, 34_000);
    run.system.set(11, 8000);
    run.look(1000);
    run.system.set(10, 66_000);
    run.look(1000);
    assert!(run.signals().iter().all(|(pid, _)| *pid == 10));
}

#[test]
fn a_refusal_is_told_once_and_the_next_one_is_tried() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.manners.insert(10, Manner::Refuses);
    run.system.set(10, 50_000);
    run.system.set(11, 20_000);
    run.look(1000);
    run.looks(50, 20);
    assert_eq!(run.signals(), [(10, Signal::Ask), (11, Signal::Ask)]);
    assert_eq!(
        run.said("could not end 10 program10: Operation not permitted"),
        1
    );
}

#[test]
fn one_that_closed_its_files_is_left_alone() {
    let mut run = Run::new("end = 40%", vec![process(10, 100)]);
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.set(10, 50_000);
    run.look(200);
    run.system.set(10, 30_000);
    run.looks(100, 200);
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
    assert_eq!(run.said("10 program10 is still running, and left alone"), 1);
}

#[test]
fn never_ends_itself_or_what_it_runs_in() {
    let mut all = vec![process(ME, 100), process(6, 100), process(5, 100)];
    all[0].parent = 6;
    all[1].parent = 5;
    let mut run = Run::new("end = 40%", all);
    for pid in [ME, 6, 5] {
        run.system.set(pid, 30_000);
    }
    run.looks(700, 20);
    assert_eq!(run.signals(), []);
}

#[test]
fn a_large_group_is_named_in_short() {
    let mut run = Run::new("end = 40%", vec![process(ME, 100)]);
    for pid in 20..80 {
        let mut one = process(pid, 900);
        one.group = 20;
        run.system.running.push(one);
    }
    run.look(200);
    run.look(20);
    assert_eq!(run.signals().len(), 60);
    assert_eq!(run.said("and 55 more of the same group"), 1);
    assert_eq!(run.said("55 more. 100 files are open"), 1);
    assert!(
        run.notices
            .last()
            .unwrap()
            .contains("and 59 other programs")
    );
}

#[test]
fn looks_more_often_when_there_is_less_time() {
    let table = |open| Table {
        open,
        limit: 491_520,
    };
    assert!((200..=250).contains(&pause(table(0), None, 0.0).as_millis()));
    let small = Table {
        open: 20_000,
        limit: 122_880,
    };
    assert!(pause(small, None, 0.0) < Duration::from_millis(60));
    assert_eq!(pause(table(490_000), None, 0.0), SHORTEST_WAIT);
    assert!(pause(table(100_000), Some(196_608), 200_000.0) < Duration::from_millis(130));
    assert_eq!(patience(table(196_608), 0.0), LONGEST_PATIENCE);
    assert_eq!(patience(table(491_520), 0.0), Duration::ZERO);
    let fast = patience(table(196_608), 150_000.0);
    assert!((900..1100).contains(&fast.as_millis()));
}

#[test]
fn a_table_that_cannot_be_read_is_an_error() {
    let mut run = Run::new("", Vec::new());
    run.system.limit = 0;
    let look = run.guard.look(&mut run.system, run.now, "14:03");
    assert!(look.is_err());
}
