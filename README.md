<img src=".github/logo.svg" width="72" height="72" alt="">

# fileguard

Watches how many files a Mac has open, and warns or ends the program that is about to use them all up.

macOS has one table for the open files of all programs together, sockets and pipes included. When a runaway program fills it, nothing can be opened any more: no program starts, system services crash, and often only a forced restart helps. Afterwards nobody can tell which program it was, because the tools that would tell need to open files themselves. fileguard has everything open that it needs before that happens.

It has nothing to do with viruses, permissions or the content of files.

## Install and update

```sh
brew install umpty/tap/fileguard
```

`brew upgrade` updates it. This works without Homebrew, and also when Homebrew asks for newer Command Line Tools. It is the same for an update:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- fileguard
```

A guard that is running notices the new version within a few seconds, or after an alarm, and goes on with it. That of the administrator is a copy of its own: run `sudo fileguard on` again after an update.

## Usage

Who has how many files open:

```sh
fileguard
```

```
14,511 of 491,520 files are open (3%)

    FILES     PID  PROGRAM
    5,754    8123  virtual machine of Docker
      412    4123  node (Editor)
      ...

347 processes of the system and of other users not counted, with at least 2,204 files: sudo shows them
```

Guard from now on, and after each login:

```sh
fileguard on
fileguard status
fileguard off
```

macOS asks once whether fileguard may show notifications. It then warns when a fifth of the table is used, and writes to `~/Library/Logs/fileguard/guard.log` who holds the files, since when, which program started it and in which directory it runs. It ends nothing. `fileguard status` names what is wrong, such as settings that are not understood or notifications that macOS does not show.

The guard itself uses about 3 MB of memory and 0.02% of a processor core.

`fileguard watch` guards in the terminal instead. `fileguard help <command>` describes every option, the JSON output and the exit codes. `fileguard completions <shell>` prints a completion script and `fileguard man` the manual page.

### Ending the program

Off by default, and new: it has been tested in full tables, but not yet for long on many Macs. Ending a program can cost work. First put on the list what may never be ended, then turn it on in the settings:

```
never = postgres
never = Docker
end = auto
```

When that limit is reached, fileguard looks for the program that took the most files in the last hour, and since it was started when that is shorter. A program that always has many is not blamed.

When it is not sure who that is, nothing is ended. That is so when the one that took the most is on your list, belongs to the system or to another user, cannot be identified, or does not end when it is told to. Then the log and a notification name it as far as macOS allows. That holds in a full table too, so the table can stay full until you end something yourself. When nine tenths are used, one more warning comes with a sound.

For an entry on your list everything counts together that its processes took. So a database with many processes is seen as one, and no smaller program is ended in its place. Other programs count for each process.

It deals with one culprit at a time. That gets the request to end (SIGTERM). When it is still there after half of the time in which the table would be full at the present speed, and at the latest after ten seconds, it is ended by force (SIGKILL). Then fileguard looks again. Processes that share the very same files are one culprit, and so are many small ones of one command that took them together.

These are never ended:

- what you put on the list with `never`
- processes of the system, and everything in `/System` and `/usr/libexec`, except virtual machines
- fileguard itself, and the shell and the terminal that it runs in
- a program that cannot be identified, for example because its file was removed while it runs

A virtual machine, such as the one of Docker, keeps the files of a shared directory open that were looked at inside. It can hold very many without a bug in any program, and ending it stops every container in it. The warning says so beforehand. `never = Docker` keeps it, and everything else of Docker, from being ended.

### As administrator

A guard of your own sees your own programs. The others are only counted together. `sudo fileguard on` starts one for the whole Mac, before anybody logs in. It sees who has the files in the system too, but it ends programs of users only. Its settings are in `/Library/Application Support/fileguard/settings` and its log is `/Library/Logs/fileguard/guard.log`.

## Configuration

`fileguard on` makes `~/Library/Application Support/fileguard/settings` with the defaults. A change is used within a few seconds, also while there is an alarm. `fileguard status` shows what the running guard uses. When something in the file is wrong, nothing is ended until that is repaired, and a notification says so.

```
warn = auto
end = off
least = auto
notify = on
never = postgres
never = Docker
never = /usr/local/bin
```

- `warn` and `end` are a share of the table, such as `20%`, or a number of files. `warn = auto` is 20%, and on a small Mac at least 12,000 files or half of the table. `end = auto` is a third of the way from there to a full table.
- `least` is what a program must have taken in the last hour to be ended. `auto` is 5%, and up to 10% on a small Mac. `end` has to be at least twice that above `warn`.
- `never` is the name of a program or an application, or a full path with everything below it. Links are followed: a directory such as `/usr/local/bin` means the programs that its links lead to. Upper and lower case are the same. Write one entry a line, without quotes. `fileguard status` shows how many running processes each entry means now, and an entry that means none is no failure, because the program may start later. With ending on the log names such entries after a change, and ten minutes after the guard started.
- `notify` is `on`, `off`, or the full path of a program that gets the title and the text as its two arguments.

The files of fileguard are in the XDG directories instead when `XDG_CONFIG_HOME` or `XDG_STATE_HOME` is set. The log starts to drop its oldest half at 1 MB.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md). The tests with a table that is really full are in `live/` and only run in a virtual Mac.

## License

[MIT](LICENSE)
