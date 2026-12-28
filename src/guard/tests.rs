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

fn never(settings: &Settings) -> Never {
    Never::new(&settings.never, None)
}

fn guard(settings: &str) -> Guard {
    let settings = Read::text(settings).settings;
    let never = never(&settings);
    Guard::new(settings, never, ME)
}

impl Run {
    fn new(settings: &str, running: Vec<Process>) -> Self {
        let mut run = Self {
            guard: guard(settings),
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

    fn set(&mut self, settings: &str) {
        let settings = Read::text(settings).settings;
        let never = never(&settings);
        self.guard.set(settings, never);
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
        ("end = 40%\nnever = Docker", "25,000 of 100,000 are in use."),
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
            usize::from(settings == "end = 40%")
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
fn asks_first_also_when_the_table_is_full() {
    let mut run = Run::new("end = 40%", vec![process(10, 100)]);
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.set(10, 200_000);
    run.look(200);
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
    run.look(20);
    assert_eq!(run.signals(), [(10, Signal::Ask), (10, Signal::Force)]);
}

#[test]
fn ends_no_more_than_needed() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.set(10, 30_000);
    run.system.set(11, 20_000);
    run.look(1000);
    for more in 0..20 {
        run.system.set(10, 30_000 + 100 * more);
        run.look(20);
    }
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
}

#[test]
fn deals_with_one_culprit_at_a_time() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.set(10, 45_000);
    run.system.set(11, 44_000);
    run.look(1000);
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
    run.look(20);
    assert_eq!(run.signals(), [(10, Signal::Ask), (11, Signal::Ask)]);
}

#[test]
fn the_next_one_waits_while_the_first_has_time() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.set(10, 42_000);
    run.system.set(11, 41_000);
    run.look(1000);
    run.looks(400, 20);
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
    run.looks(200, 20);
    let first = [(10, Signal::Ask), (10, Signal::Force), (11, Signal::Ask)];
    assert_eq!(run.signals(), first);
}

#[test]
fn a_member_of_the_group_that_took_nothing_is_spared() {
    let mut all: Vec<Process> = (20..23).map(|pid| process(pid, 100)).collect();
    for one in &mut all {
        one.group = 20;
    }
    all.push(process(30, 17_000));
    all[1].files = Some(2000);
    all[2].files = Some(2000);
    let mut run = Run::new("end = 40%", all);
    run.look(1000);
    run.system.manners.insert(20, Manner::IgnoresAsking);
    run.system.set(20, 60_000);
    run.look(100);
    run.looks(100, 20);
    assert_eq!(run.signals(), [(20, Signal::Ask), (20, Signal::Force)]);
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
fn a_family_goes_together_and_nobody_else() {
    let mut family = vec![process(10, 100), process(11, 100), process(12, 100)];
    family[1].parent = 10;
    let mut run = Run::new("end = 40%", family);
    for pid in [10, 11] {
        run.system.set(pid, 45_000);
        run.system.shared.insert(pid, 45_000);
    }
    run.system.set(12, 8000);
    run.system.base = 45_000;
    run.look(1000);
    assert_eq!(run.signals(), [(10, Signal::Ask), (11, Signal::Ask)]);
    run.system.base = 0;
    run.looks(200, 20);
    assert_eq!(run.signals().len(), 2);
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
    run.looks(400, 20);
    assert_eq!(run.said("nothing is ended"), 0);
    run.looks(400, 20);
    assert_eq!(run.signals().len(), 1, "it is not sure whose they are");
    assert_eq!(run.said("nothing is ended"), 1);
}

#[test]
fn one_that_does_not_die_is_not_paid_for_by_another() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.manners.insert(10, Manner::Lingers);
    run.system.set(10, 88_000);
    run.system.set(11, 11_500);
    run.looks(500, 20);
    assert_eq!(run.signals(), [(10, Signal::Ask), (10, Signal::Force)]);
    let line = "nothing is ended: 10 program10 took the most, 87,900 files since 14:02, and it does not end";
    assert_eq!(run.said(line), 1);
}

#[test]
fn one_that_comes_back_is_ended_each_time() {
    let mut run = Run::new("end = 40%", Vec::new());
    for pid in 20..25 {
        let again = process(pid, 45_000);
        run.system.paths.insert(pid, "/opt/loop".into());
        run.system.running.push(again);
        run.look(200);
        run.look(20);
    }
    assert_eq!(run.signals().len(), 5);
    assert_eq!(run.said("calm again"), 5);
    let last = run.notices.last().unwrap();
    assert!(last.starts_with("Ended loop 5 times / "), "{last}");
    run.look(3_600_000);
    run.system.set(30, 45_000);
    run.look(200);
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
        run.said("nothing is ended: processes of the system or of other users took the most, up to 45,000"),
        1
    );
    assert_eq!(
        run.said(
            "not counted: 1 process of the system and of other users, with at least 45,000 files"
        ),
        1
    );
    assert!(run.notices[0].contains("Not by a program of yours. Nothing is ended."));

    let mut run = Run::new("never = program10", vec![process(10, 100), root]);
    run.system.base = 45_000;
    run.look(200);
    assert!(run.notices[0].contains("Not by a program of yours."));

    let mut run = Run::new("end = 40%\nnever = program10", vec![process(10, 100)]);
    run.system.set(10, 60_000);
    run.look(200);
    assert_eq!(run.signals(), []);
    assert_eq!(
        run.said("10 program10 took the most, 59,900 files since 14:02, and it is on the list"),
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
fn a_refusal_is_told_once_and_nobody_else_is_tried() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    run.system.manners.insert(10, Manner::Refuses);
    run.system.set(10, 50_000);
    run.system.set(11, 20_000);
    run.look(1000);
    run.looks(500, 20);
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
    assert_eq!(
        run.said("could not end 10 program10: Operation not permitted"),
        1
    );
    assert_eq!(run.said("nothing is ended: 10 program10 took the most"), 1);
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
    run.look(1000);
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

#[test]
fn nobody_is_blamed_without_notes() {
    let steady = process(10, 30_000);
    let mut run = Run::new("end = 40%", vec![steady.clone(), process(11, 100)]);
    assert!(run.notices[0].starts_with("Many files are open / "));
    assert!(run.notices[0].contains("program10 has the most, 30,000."));
    run.system.set(11, 18_000);
    run.look(1000);
    assert_eq!(
        run.signals(),
        [(11, Signal::Ask)],
        "the one that grew since the start"
    );

    let mut run = Run::new("end = 40%", vec![steady, process(11, 65_000)]);
    run.looks(500, 20);
    assert_eq!(run.signals(), [], "nobody grew, although it is nearly full");
    assert_eq!(
        run.said("nothing is ended: no program took 5,000 files since 14:02"),
        1
    );
}

/// The table is full, somebody is known to have done it, and nothing of that may be ended.
#[test]
fn a_full_table_is_no_reason_to_end_another_one() {
    let steady = process(13, 9000);
    let normal = process(11, 100);
    let run = |settings: &str, prepare: &dyn Fn(&mut Fake)| {
        let mut run = Run::new(
            settings,
            vec![process(10, 100), normal.clone(), steady.clone()],
        );
        run.system.set(11, 5900);
        prepare(&mut run.system);
        run.look(1000);
        run.looks(1500, 20);
        run
    };
    let kept = run("end = 40%\nnever = program10", &|system| {
        system.set(10, 80_000);
    });
    assert_eq!(kept.signals(), []);
    let line = "nothing is ended: 10 program10 took the most, 79,900 files since 14:02, and it is on the list";
    assert_eq!(kept.said(line), 1);
    let last = kept.notices.last().unwrap();
    assert_eq!(
        last,
        "Too many files are open / program10 took 79,900. It is on your list of programs that are never ended."
    );

    let hidden = run("end = 40%", &|system| system.base = 80_000);
    assert_eq!(hidden.signals(), []);
    assert_eq!(
        hidden.said("nothing is ended: processes of the system or of other users"),
        1
    );

    let removed = run("end = 40%", &|system| {
        system.gone.insert(12);
        system.set(12, 80_000);
    });
    assert_eq!(removed.signals(), []);

    let lingers = run("end = 40%", &|system| {
        system.set(10, 80_000);
        system.manners.insert(10, Manner::Lingers);
    });
    assert_eq!(lingers.signals(), [(10, Signal::Ask), (10, Signal::Force)]);
}

#[test]
fn no_force_when_another_one_took_more_meanwhile() {
    for hidden in [false, true] {
        let all = vec![process(9, 30_000), process(10, 100), process(12, 100)];
        let mut run = Run::new("end = 40%\nnever = program12", all);
        run.system.manners.insert(10, Manner::IgnoresAsking);
        run.system.set(10, 11_000);
        run.look(1000);
        assert_eq!(run.signals(), [(10, Signal::Ask)]);
        if hidden {
            run.system.base = 20_000;
        } else {
            run.system.set(12, 20_000);
        }
        run.looks(1000, 20);
        assert_eq!(run.signals(), [(10, Signal::Ask)]);
        assert_eq!(
            run.said("10 program10 is left alone now: another one took more"),
            1
        );
        assert_eq!(run.said("nothing is ended: "), 1);
    }
}

#[test]
fn a_listed_program_counts_with_all_its_processes() {
    let settings = "end = 40%\nnever = Docker";
    let many = || {
        let mut all: Vec<Process> = (20..25).map(|pid| process(pid, 100)).collect();
        all.extend([process(9, 12_000), process(10, 100)]);
        let mut run = Run::new(settings, all);
        for pid in 20..25 {
            let path = format!("/Applications/Docker.app/Contents/MacOS/part{pid}");
            run.system.paths.insert(pid, path.into());
        }
        run
    };
    let mut run = many();
    for pid in 20..25 {
        run.system.set(pid, 6100);
    }
    run.system.set(10, 7600);
    run.looks(100, 20);
    assert_eq!(run.signals(), []);
    assert_eq!(
        run.said("20 part20 (Docker) and 4 others took the most, 30,000 files since 14:02, and it is on the list"),
        1,
        "{:?}",
        run.lines
    );

    run.system.set(10, 31_000);
    run.looks(100, 20);
    assert_eq!(run.signals(), [(10, Signal::Ask)]);

    let mut run = many();
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.set(10, 28_000);
    run.look(1000);
    assert_eq!(run.signals(), [(10, Signal::Ask)]);
    for pid in 20..25 {
        run.system.set(pid, 6500);
    }
    run.looks(1000, 20);
    assert_eq!(run.signals(), [(10, Signal::Ask)], "no force");
}

#[test]
fn two_culprits_that_overtake_each_other_are_ended_one_by_one() {
    let mut run = Run::new("end = 40%", vec![process(10, 100), process(11, 100)]);
    for pid in [10, 11] {
        run.system.manners.insert(pid, Manner::IgnoresAsking);
    }
    let mut files = 19_800;
    while run.signals().len() < 4 && files < 200_000 {
        files += 300;
        for (pid, more) in [(10, files / 50 % 2 * 200), (11, files / 100 % 3 * 150)] {
            if run.system.running.iter().any(|process| process.pid == pid) {
                run.system.set(pid, files + more);
            }
        }
        run.look(20);
    }
    let mut asked: Vec<i32> = Vec::new();
    for (index, (pid, signal)) in run.signals().iter().enumerate() {
        let expected = [Signal::Ask, Signal::Force][index % 2];
        assert_eq!(*signal, expected, "{:?}", run.signals());
        asked.push(*pid);
    }
    assert_eq!((asked[0], asked[2]), (asked[1], asked[3]));
    assert_ne!(asked[0], asked[2]);
    assert!(files < 70_000, "{files}");
    assert_eq!(run.said("is left alone now"), 0);
}

#[test]
fn looks_once_a_second_when_nothing_may_be_ended_and_at_once_when_it_grows() {
    let all = vec![process(10, 100), process(11, 100), process(12, 100)];
    let mut run = Run::new("end = 40%\nnever = program10", all);
    run.system.set(10, 45_000);
    run.look(1000);
    assert_eq!(run.said("nothing is ended: "), 1);
    let before = run.system.scans;
    for turn in 0..1500 {
        run.system.set(12, 100 + turn % 7 * 50);
        run.look(20);
    }
    let scans = run.system.scans - before;
    assert!((25..=32).contains(&scans), "{scans} in 30 seconds");

    run.system.set(10, 20_000);
    run.system.set(11, 21_000);
    run.looks(50, 20);
    let before = run.system.scans;
    run.system.set(11, 26_000);
    run.look(20);
    assert_eq!(run.system.scans, before + 1, "fast growth is seen at once");
    assert_eq!(run.signals(), [(11, Signal::Ask)]);
}

/// Between two looks at all processes, one that grows by a hundredth of the table starts another.
#[test]
fn growth_of_one_hundredth_is_looked_at_at_once_when_nothing_may_be_ended() {
    let all = vec![process(10, 100), process(11, 100)];
    let mut run = Run::new("end = 40%\nnever = program10", all);
    run.system.set(10, 45_000);
    run.look(1000);
    assert_eq!(run.said("nothing is ended: "), 1);
    let before = run.system.scans;
    run.system.set(11, 1099);
    run.look(20);
    assert_eq!(run.system.scans, before, "less than a hundredth");
    run.system.set(11, 1100);
    run.look(20);
    assert_eq!(run.system.scans, before + 1, "a hundredth");
    run.look(20);
    assert_eq!(run.system.scans, before + 1);
    run.system.set(11, 47_000);
    run.look(20);
    assert_eq!(run.signals(), [(11, Signal::Ask)]);
}

#[test]
fn the_last_warning_is_loud_and_comes_once() {
    let mut run = Run::new("", vec![process(10, 100)]);
    let mut loud = Vec::new();
    for files in [30_000, 60_000, 85_000, 92_000, 93_000, 99_000] {
        run.system.set(10, files);
        let outcome = run.look(1000);
        assert_eq!(outcome.room, files < 98_500);
        loud.extend(outcome.notice.filter(|notice| notice.loud));
    }
    assert_eq!(loud.len(), 1);
    assert_eq!(loud[0].title, "program10 opened 91,900 files");
}

#[test]
fn entries_that_mean_nothing_are_named_while_programs_are_ended() {
    let settings = "end = 40%\nnever = program10\nnever = nobody";
    let mut run = Run::new(settings, vec![process(10, 100)]);
    assert_eq!(run.guard.idle_entries(&mut run.system), ["nobody"]);
    run.set("never = nobody");
    assert_eq!(run.guard.idle_entries(&mut run.system), [] as [String; 0]);
}

#[test]
fn notes_go_on_during_an_alarm() {
    let mut run = Run::new("end = 40%", vec![process(12, 100), process(13, 100)]);
    run.system.set(13, 12_000);
    run.system.base = 15_000;
    run.look(1000);
    run.looks(48 * 6, 600_000);
    run.system.set(12, 11_500);
    run.system.base = 17_000;
    run.look(1000);
    assert_eq!(run.signals(), [(12, Signal::Ask)]);
}

#[test]
fn settings_change_during_an_alarm() {
    let mut run = Run::new("end = 40%", vec![process(10, 100)]);
    run.system.set(10, 25_000);
    run.look(1000);
    run.set("end = 40%\nnever = program10");
    run.system.set(10, 60_000);
    run.looks(1000, 20);
    assert_eq!(run.signals(), []);
    assert_eq!(run.said("it is on the list"), 1);
    run.set("end = 40%");
    run.looks(60, 20);
    assert_eq!(
        run.signals()[0],
        (10, Signal::Ask),
        "and off the list again"
    );
}

#[test]
fn what_was_asked_is_spared_when_it_comes_on_the_list_or_ending_goes_off() {
    for off in [false, true] {
        let mut run = Run::new("end = 40%", vec![process(10, 100)]);
        run.system.manners.insert(10, Manner::IgnoresAsking);
        run.system.set(10, 50_000);
        run.look(1000);
        if off {
            run.guard.stop_ending();
        } else {
            run.set("end = 40%\nnever = program10");
        }
        run.looks(1000, 20);
        assert_eq!(run.signals(), [(10, Signal::Ask)]);
        assert_eq!(
            run.said("is left alone now: it is on the list"),
            usize::from(!off)
        );
    }
}

#[test]
fn each_program_gets_its_own_time() {
    let steady = process(9, 33_000);
    let mut run = Run::new(
        "end = 40%",
        vec![steady, process(10, 100), process(11, 100)],
    );
    run.system.manners.insert(10, Manner::IgnoresAsking);
    run.system.manners.insert(11, Manner::IgnoresAsking);
    run.system.set(10, 8000);
    run.look(1000);
    run.looks(520, 20);
    assert_eq!(run.signals(), [(10, Signal::Ask), (10, Signal::Force)]);
    run.looks(400, 20);
    run.system.set(11, 8000);
    run.look(8000);
    run.looks(100, 20);
    assert_eq!(run.signals()[2..], [(11, Signal::Ask)]);
}

#[test]
fn a_refusal_is_forgotten_after_a_while() {
    let mut run = Run::new("end = 40%", vec![process(10, 100)]);
    run.system.manners.insert(10, Manner::Refuses);
    run.system.set(10, 41_000);
    run.look(1000);
    run.system.set(10, 30_000);
    run.looks(60, 200);
    run.system.manners.clear();
    run.system.set(10, 41_000);
    run.look(1000);
    assert_eq!(run.signals(), [(10, Signal::Ask), (10, Signal::Ask)]);
    assert_eq!(run.system.running, [] as [Process; 0]);
}

#[test]
fn a_program_without_a_file_is_never_ended() {
    let mut run = Run::new("end = 40%", Vec::new());
    run.system.gone.insert(10);
    run.system.set(10, 60_000);
    run.looks(100, 20);
    assert_eq!(run.signals(), []);
    assert_eq!(run.said("and it could not be identified"), 1);
}
