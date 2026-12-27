<img src=".github/logo.svg" width="72" height="72" alt="">

# fileguard

Watches how many files a Mac has open, and warns or ends the program that is about to use them all up.

Not released yet.

macOS has one table for the open files of all programs together, sockets and pipes included. When a runaway program fills it, nothing can be opened any more: no program starts, system services crash, and often only a forced restart helps. Afterwards nobody can tell which program it was, because the tools that would tell need to open files themselves. fileguard has everything open that it needs before that happens.

It has nothing to do with viruses, permissions or the content of files.

## Install and update

```sh
brew install umpty/tap/fileguard
```

`brew upgrade` updates it. Without Homebrew, for the first time and for every update:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- fileguard
```

A guard that is running notices the new version within ten seconds and goes on with it. That of the administrator is a copy of its own: run `sudo fileguard on` again after an update.

## Usage

Who has how many files open:

```sh
fileguard
```

```
14,511 of 491,520 files are open (2%)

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

macOS asks once whether fileguard may show notifications. It then warns when a fifth of the table is used, and writes to `~/Library/Logs/fileguard/guard.log` who holds the files, since when, which program started it and in which directory it runs. It ends nothing until you ask for that. `fileguard status` names what is wrong, such as settings that are not understood or notifications that macOS does not show.

The guard itself uses about 2 MB of memory and 0.02% of a processor core.

`fileguard watch` guards in the terminal instead. `fileguard help <command>` describes every option, the JSON output and the exit codes. `fileguard completions <shell>` prints a completion script and `fileguard man` the manual page.

### Ending the program

Ending a program can cost work, so it is off by default. To turn it on, change one line in the settings:

```
end = 40%
```

When 40% of the table is used, the program that took the most files in the last hour gets the request to end (SIGTERM). When it is still there after half of the time in which the table would be full at the present speed, and at the latest after ten seconds, it is ended by force (SIGKILL). When the table fills within two seconds, everything that took enough is ended, and when it is nearly full already, without asking first. When no single program took enough, but the processes of one command did together, they are all ended.

These are never ended:

- processes of the system, and everything in `/System` and `/usr/libexec`, except virtual machines
- fileguard itself, and the shell and the terminal that it runs in
- what you put on the list with `never`

A virtual machine, such as the one of Docker, keeps the files of a shared directory open that were looked at inside. It can hold very many without a bug in any program, and ending it stops every container in it. The warning says so beforehand. `never = Docker` keeps it, and everything else of Docker, from being ended.

### As administrator

A guard of your own sees your own programs. The others are only counted together. `sudo fileguard on` starts one for the whole Mac, before anybody logs in. It sees who has the files in the system too, but it ends programs of users only. Its settings are in `/Library/Application Support/fileguard/settings` and its log is `/Library/Logs/fileguard/guard.log`.

## Configuration

`fileguard on` makes `~/Library/Application Support/fileguard/settings` with the defaults. A change is picked up within ten seconds. When something in it is wrong, the guard goes on with the settings it had, and says so.

```
warn = auto
end = off
least = 5%
notify = on
never = postgres
never = Docker
never = /usr/local/bin
```

- `warn` and `end` are a share of the table, such as `20%`, or a number of files. `warn = auto` is 20%, and on a small Mac at least 12,000 files or half of the table.
- `least` is what a program must have taken in the last hour to be ended.
- `never` is the name of a program or an application, or a path with everything below it. Upper and lower case are the same. `fileguard status` shows how many running processes each one means.
- `notify` is `on`, `off`, or the full path of a program that gets the title and the text as its two arguments.

The files of fileguard are in the XDG directories instead when `XDG_CONFIG_HOME` or `XDG_STATE_HOME` is set. The log starts to drop its oldest half at 1 MB.

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md). The tests with a table that is really full are in `live/` and run on the workers of GitHub only.

## License

[MIT](LICENSE)
