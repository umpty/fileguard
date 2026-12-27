<img src=".github/logo.svg" width="72" height="72" alt="">

# fileguard

Warns before a runaway program uses up the open files of a Mac, says which one it is, and ends it if you want that.

Not released yet.

## Install and update

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/umpty/install/main/install.sh | sh -s -- fileguard
```

Windows:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/umpty/install/main/install.ps1))) -Name fileguard
```

Run the same command again to update. With Homebrew: `brew install umpty/tap/fileguard` and `brew upgrade`.

## Usage

```sh
fileguard
```

## Development

```sh
make check
```

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
