# Brief

| Field | Value |
|---|---|
| Size | tool |
| Blueprint | [cli.md](https://github.com/umpty/handbook/blob/main/blueprints/cli.md) |
| Stack | rust |
| Owner | ssl |

## Problem

macOS keeps the open files of all processes in one table (`kern.maxfiles`: 491,520 on a large Mac, 30,720 on a small one). A program that leaks, or a virtual machine that shares many files with its host, can fill it within a second. Then nothing can be opened: programs crash when they start, system services crash, and only a forced restart helps. Afterwards nobody knows which program did it.

## Users

People who run development servers, file watchers, containers, build tools and other programs with many files on their Mac, and lost work to this once. They are at home in a terminal.

## Prior art

Searched for on the web, on GitHub, in Homebrew and on crates.io on 2026-12-27. Nothing was found that guards this table on macOS and acts. The tools marked as used were started on a worker of GitHub while the table was full.

| Tool | Used or read | Gets right | Gets wrong | We take |
|---|---|---|---|---|
| `lsof`, `ps`, `top`, `sysctl`, `kill`, a shell | Used | Tell everything on a calm day | Crash at once when they are started while the table is full | Be there before it happens |
| lsofrs 4.11 | Used | The processes with the most files, live, and a search for leaks | Crashes at start in a full table too. No limit of the system, no warning, no ending | The list with the most first |
| Open Files Gauge Widget | Read | Shows how full the table is on the desktop | Looks every five minutes, names nobody and does nothing | Nothing |
| The check inside cua (a tool for virtual machines) | Read | Refuses to start another machine when the table is nearly full, and names the largest holders | Only at that moment, only for itself | Nothing |
| earlyoom, systemd-oomd | Read, their manuals | The same idea for memory on Linux: ask at one limit, force at the next, look less often when there is room, a list to avoid | No macOS, no files | Asking first, looking by how much room there is, the list |

## What makes this one worth using

1. It works while the table is full: it opens nothing, starts nothing and still counts, writes its log and ends the culprit. `live/full.sh` proves it.
2. It names the program that took the files, not the one that has most: a virtual machine that always has 60,000 is not blamed for the 100,000 that a script opened just now.
3. It ends nothing unless asked to, and then asks the program first for as long as there is time.

## Stack

Rust, by step 3 of [stack.md](https://github.com/umpty/handbook/blob/main/stack.md): one binary, little memory, and it has to react within milliseconds while nothing can be loaded any more. Swift was the other candidate, because this is macOS only. Everything needed here is a C interface of the kernel, and nothing of the Apple frameworks, so Swift would add its runtime and give nothing back.

## Scope

- `fileguard` lists who has how many files open.
- `fileguard watch` guards: a log and a notification at one limit, and when it is turned on, ending the culprit at another.
- `fileguard on`, `off` and `status` for a guard that starts by itself, of a user or of the administrator.
- Settings: both limits, the least a program must have taken, notifications, and programs that are never ended.

## Non goals

- Memory, processor time or the limit of files of one process.
- Linux. It has the same table, and other ways to read and guard it.
- Raising the limits of the system.
- Telling where in a program the leak is.

## Updates

Homebrew or the umpty installer, and the same command again. A running guard notices that its program or its settings changed and starts again in the same process. The guard of the administrator runs a copy that only the administrator can change, so it is renewed with `sudo fileguard on`. Settings are read by name, and an unknown one is reported and skipped.

## Budgets

| Budget | Target | Measured by |
|---|---|---|
| Processor time while nothing happens | under 0.1% of one core | `live/measure.sh` |
| Memory, also after a long time | under 5 MB | `live/measure.sh` |
| From crossing the limit to the culprit being gone, in a full table | under 0.5 s | `live/measure.sh` |
| Start, `--version` | under 50 ms | `live/measure.sh` |

Measured on a busy Apple M4 Max with macOS 27.2: 0.33 s of processor time in 31 minutes, which is 0.02% of a core, 2 MB of memory and 4 open files, all of it flat, also for a guard that was above its first limit for the whole time. The tests with a full table passed on macOS 15, 26 and 27. In a full table on a worker of GitHub with macOS 26: from the last look before the limit to the culprit being gone 0.08 to 0.1 s.

## Entry points

| Input | Defended against |
|---|---|
| Arguments and the settings file | Parsed into types. Limits that can never be reached or are in the wrong order are refused. A file over 256 KB is not read. A guard whose settings are wrong only warns |
| Names, paths and directories of processes | Control characters, line breaks and characters that cannot be seen are written out as codes, in the list, the log and every message. JSON holds the exact text. The title and the text of a notification are arguments of a program, never part of a script |
| A process that ends while it is looked at | A signal carries the version of the process and the kernel checks it, so a new program with an old id is never hit. Where the system lacks that call, the version is compared right before |
| A program that calls itself `loginwindow` | What belongs to the system is decided by its user and its path, not by its name |
| The path of the log | A symbolic link or something that is not a file is refused. One guard at a time holds the lock on it |
| The program of the administrator's guard | It is a copy in a directory that only the administrator can write to, and refused otherwise |

Out of scope: a program that fills the table on purpose and hides from the guard, for example by handing its files from process to process faster than the guard looks.

## Choices

- **Who took it.** While all is calm, the guard notes every ten minutes how many files each process has, and keeps that for an hour. In an emergency it goes by what each one took since the oldest note, so a slow leak is seen, and a program that always has many files is not blamed.
- **How often it looks.** Pipes can be opened at 2 million files a second in a test, ordinary files at 150,000 to 300,000. The guard sleeps for as long as the free part of the table takes at the first speed, between 20 ms and 250 ms.
- **How long it waits after asking.** Half of the time that is left at the present speed, and at most ten seconds.
- **Files that are shared.** Processes that were forked can hold the same file, and it closes with the last of them. A sample of 64 files tells how many would really close, and the guard goes on until that is enough.
- **Virtual machines.** The process of a virtual machine is in `/System`, but it is a program of the user, and one of the likely culprits. It is ended like any other, which is like pulling its plug.
- **Notifications** come from a small application that `fileguard on` makes on the Mac itself, from a copy of the program and the mark, with a signature that has no name. macOS shows the name and the mark of an application only, and nothing here needs a certificate for that. Without that application they come from Script Editor. While macOS waits for the answer whether fileguard may show anything it reports the same as after a refusal, so nothing is shown then, and `fileguard status` and the log say so.
- **The log** is cut in place, because a second file cannot be opened in an emergency.
- **`warn = auto`.** A small Mac can have 30,720 files open, and an ordinary day takes a third of that. A flat 20% would warn there all the time.

## Deviations

- **macOS only**, although the blueprint asks for Linux and Windows builds.
- **`status` exits 1 when the guard is off**, so that a script can use it.

## Done

- In a full table the culprit is ended, the log says who it was, and the table is free again, also when several processes fill it, when they share their files, when the culprit ignores the request, and when it is started again each time.
- A culprit that may not be ended is named as far as the system allows, and nothing else is ended.
- After a crash the service is back, and after an update it runs the new version.
- Every option, setting, exit code and JSON field is documented and tested.
- The budgets are met.
