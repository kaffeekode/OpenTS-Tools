# OpenTS-Tools

A Rust/egui tool for editing and checking routes, scenarios, consists and assets of **Train Simulator / RailWorks** (Windows).

> [!WARNING]
> **Unfinished, unofficial, use at your own risk.** The program changes game files. Read [Safety](#safety) and the
> verification status in [docs/FEATURES.md](docs/FEATURES.md) before you touch a real install, and try everything on a copy first.

> **An independent project.** OpenTS-Tools is only *inspired by* the original TS-Tools: it is a new program written from
> scratch that contains no code or data of the original, is not made by its author and is not endorsed by them. It covers many
> of the original's most common functions, but **not all of them** (see [docs/FEATURES.md](docs/FEATURES.md)).
>
> **Not affiliated with, endorsed by or sponsored by Dovetail Games, RailWorks or Kuju.**
> "Train Simulator", "RailWorks" and all related names are trademarks of their respective owners.

## AI disclaimer

This project was built **largely with AI** (Anthropic's Claude, through Claude Code), directed by the maintainer. Code,
tests, documentation and translations are AI-generated and have **not been reviewed line by line by a human**. Tests written
by the same AI that wrote the code do not prove it correct. Expect mistakes, keep backups and report what you find.

## Safety

* The program **modifies game files** (`.bin`, `.xml`, `Scenario.bin`, tiles, blueprints). A `.bak` copy is kept before a
  change (saving a scenario makes a new numbered one each time), but this is not a substitute for your own backup.
* **Test on a copy** of the install or of a route first. Back up `Assets\` and `Content\` before bulk operations.
* In an open scenario every change (vehicles, trains, properties) is only **marked** and written when you press *Speichern* (Ctrl+S).
  Both scenario files are then written together or not at all, with numbered backups and a read-back check. Swap rules over
  several scenarios, restoring a backup, savegames and deleting a scenario act at once, after a confirmation. Try one **copy of a
  scenario in the game** before using it on many.
* Edited scenarios' `.MD5` files are deleted so the game recreates them; the game was not started on every result.
* No warranty (see [LICENSE](LICENSE)).

## What you get

* **Route check** - index the `Assets\` folder (loose files and `.ap` archives), check a route and its scenarios for missing
  assets with tile and position, export a CSV report.
* **Vehicle swap** - open a scenario and see all its trains at once; missing or unwanted vehicles are replaced from a cache of
  the providers you load. The app proposes the logical replacement first (electric loco for electric loco, coach for coach,
  DMU for DMU), other classes only on request. Changes are marked, saved together in the background and can be undone. A preview picture is shown where the vehicle has one.
  A route-wide view lists every missing vehicle in all scenarios.
* **Scenario editor** - rename, delete, insert and take over trains, flip and duplicate vehicles, load and unload wagons, start speed,
  start time, trigger distance, service class, names and briefing, date, season and weather.
* **Consists and Quick Drive** - read, compare, edit and build consists and fragments, binary QD consists.
* **Assets** - clone (also for reskins), make dead, physics curves, LODs and more.
* **Packaging** - pack a route's assets, scenarios and reskins into a folder or zip.
* **Tools** - `.ap` archives, a `serz64` XML/bin editor, DCSV/CSV, textures, cache cleanup, backup, track height.
* **Eight UI languages** - German, English, French, Italian, Spanish, Dutch, Polish, Russian (machine translated, see below).

How far each area has been verified is listed in [docs/FEATURES.md](docs/FEATURES.md).

## Getting started

1. Build it (see [Building](#building-from-source)) and start `target\release\OpenTS-Tools.exe`.
2. Open **Einstellungen** (settings) and choose the RailWorks folder; a Steam default is only a suggestion. The app starts without an
   installation, but there is nothing to work on until a folder is set.
3. Pick a route on the **Strecken** page; its assets are checked automatically. Open a scenario with *Bearbeiten*.
4. For vehicle swaps, load the providers you want in the replacement list once; they are remembered in `vehicle_cache.txt`
   next to the program. **Settings -> Anbieter für den Fahrzeugtausch** chooses which of them are offered: all loaded ones,
   a template of your own, or none until you pick per scenario.

## When something goes wrong

* **The build fails at linking** - Git for Windows ships its own `link.exe`; put the MSVC linker first in `PATH` (see Building).
* **Editing a `.bin` file fails** - it needs `serz64.exe` in the RailWorks root; reading routes and scenarios works without it.
* **The first check takes a while** - indexing a full `Assets\` (about a million files) takes 20-25 seconds.
* **A cloned scenario is not shown in the game** - RailWorks may show it only after a restart.
* **You want a change back** - use *Rückgängig* right after saving, or copy the `.bak` next to the changed file back.
* **Something looks wrong** - please open an issue with what you did and what you saw.

## Known limits

* Correctness is **not proven** beyond the status in [docs/FEATURES.md](docs/FEATURES.md). Many functions rest on assumptions
  about the game file formats and are not verified against a real RailWorks run.
* Only loose files are edited in most tools; scenarios and tiles that exist only inside `.ap` archives are mostly read-only.
* A filename match is not proof that the game resolves a reference exactly like that.
* Translations are machine-made and not proofread by native speakers; corrections via pull request are welcome. Messages that
  originate in `ts-core` (mostly error texts) are still German/English only.
* Some areas are intentionally not implemented (see [docs/FEATURES.md](docs/FEATURES.md#not-included)).

## Documentation

| Document | What is in it |
| --- | --- |
| [docs/GUIDE.md](docs/GUIDE.md) | short user guide (German and English) |
| [docs/FEATURES.md](docs/FEATURES.md) | what each area does and how far it is verified; what is not included |
| [docs/TESTING.md](docs/TESTING.md) | running the tests, including the opt-in tests with real game data |

## Building from source

Install Rust (rustup, MSVC toolchain) and the Visual Studio 2022 Build Tools (C++ workload, Windows SDK).

```powershell
cargo run --release -p ts-app            # the GUI
cargo build --release -p ts-app          # target\release\OpenTS-Tools.exe
cargo run --release -p ts-core --example check_route -- "<RailWorks folder>" "*"   # CLI: check all routes
cargo test --release                     # whole workspace
```

If the build fails at linking, put the MSVC linker first in `PATH` (adjust the version to your install):

```powershell
$env:PATH = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC\<version>\bin\Hostx64\x64;" + $env:PATH
```

## Repository layout

```
.
├── ts-core/     the library: assets index, route, scenario and consist logic, editors (no UI)
│   ├── src/       the library code
│   ├── examples/  small command line tools
│   └── tests/     integration tests (some opt-in, see docs/TESTING.md)
├── ts-app/      the egui front end
│   ├── src/       views and widgets
│   └── locales/   UI texts, one .tsv per module (German source text and 7 translations)
└── docs/        documentation
```

UI texts live in `ts-app/locales/*.tsv` (German source text = key, 8 columns); see `ts-app/src/i18n.rs`.

## Versions

The version is the date of the build, for example `2026.12.20` (a second build on the same day gets `.2`, then `.3`). The pipeline
sets the matching git tag itself. There are no major or
minor numbers to maintain. The version is shown in the window title.

### Updates

**Settings -> Version und Updates** shows the version and can update the program from the GitHub releases of this project.

* **Check at start (on by default):** once per start the program asks `api.github.com` for the latest published release.
  Only that one request is sent, with the User-Agent `OpenTS-Tools/<version>`; no names, paths, machine data or other
  identifying headers (only the standard `Host` and `Accept`). Errors and missing internet are ignored silently. When a newer version exists, a small *Update verfügbar* chip
  appears in the status bar. Switch the check off with the checkbox *Beim Start nach Updates suchen* (stored in
  `update_settings.txt` next to the program); *Nach Updates suchen* checks by hand.
* **Nothing is downloaded or installed without a click** and a confirmation. The update downloads the release zip and
  `SHA256SUMS.txt` over HTTPS from GitHub only, refuses to install when the checksum file is missing or does not match,
  takes only `OpenTS-Tools.exe` out of the zip, renames the running program to `OpenTS-Tools.exe.old` (deleted at the next
  start; put back automatically if the replacement fails) and moves the new one into place. Settings and caches next to the
  program are not touched. Then *Neu starten*.
* It needs **published** releases (drafts are not visible to it); without one it says *Keine veröffentlichte Version gefunden*.
  Development builds (another file name, or in a `target` folder) can check but do not install.
* The program has **no code signature**, so Windows SmartScreen may warn when the new version is started.

## Contributing

Issues and pull requests are welcome. Please keep `cargo test --release` green, add a test for new logic, and run new
functions on a **copy** of game data before you describe them as working.

## License

Copyright (C) 2026 kaffeekode.

This project is licensed under the **GNU Affero General Public License, version 3** ([LICENSE](LICENSE), `AGPL-3.0-only`).
If you change it and distribute it, or let others use your changed version over a network, you must offer them the
corresponding source under the same license. Rust dependencies keep their own licenses (egui/eframe, quick-xml, rayon,
thiserror, walkdir, zip, sha2, serde_json, png, ureq, rustls, ring, webpki-roots and their transitive dependencies; all
permissive (MIT, Apache-2.0, ISC, BSD, CDLA-Permissive-2.0 for the root certificate list) and usable under the AGPL; see `Cargo.lock`).

The release zip carries all library licence texts in `THIRD-PARTY-LICENSES.txt` (written by `.github/third_party.py`).

No third-party template files are redistributed or read. "Train Simulator", "RailWorks" and related names belong to their
owners; this is an independent project and is not affiliated with them.

---

# Kurzfassung (Deutsch)

**OpenTS-Tools** ist ein unabhängiges, inoffizielles Werkzeug für Train Simulator / RailWorks (Strecken, Szenarien,
Consists, Assets, Quick-Drive, Paketierung) mit egui-Oberfläche. Es ist vom ursprünglichen TS-Tools nur *inspiriert*, von
Grund auf neu geschrieben und enthält weder Code noch Daten des Originals. Übernommen sind viele, aber nicht alle
Funktionen, vor allem die häufigsten. Kein Bezug zu Dovetail Games, RailWorks oder Kuju.

* **KI-Hinweis:** Weitgehend mit KI (Claude von Anthropic, über Claude Code) entstanden. Code, Tests, Doku und
  Übersetzungen sind KI-generiert und nicht Zeile für Zeile von einem Menschen geprüft.
* **Status:** unfertig, Korrektheit nicht bewiesen; Einzelheiten in [docs/FEATURES.md](docs/FEATURES.md).
* **Sicherheit:** Das Programm ändert Spieldateien. Änderungen am Szenario werden nur vorgemerkt und erst mit *Speichern*
  geschrieben; vorher entsteht eine `.bak`. Das ersetzt keine eigene Sicherung. Erst an einer Kopie testen, besonders Fahrzeugtausch und Szenarioklon im Spiel.
* **Bauen:** `cargo run --release -p ts-app`, `cargo test --release` (Rust mit MSVC, Visual-Studio-2022-Build-Tools).
* **Lizenz:** GNU Affero General Public License, Version 3 ([LICENSE](LICENSE)).
