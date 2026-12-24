# OpenTS-Tools: Kurzanleitung / Short guide

Diese Anleitung wird mit dem Programm gepflegt (Knopf "Hilfe" unter Einstellungen, "Version und Updates").
This guide is kept with the program (button "Help" under Settings, "Version and updates").

## Deutsch

### Erste Schritte
1. Einstellungen: den RailWorks-Ordner eintragen (mit `serz64.exe`, `Assets` und `Content`). Die Haken zeigen, ob alles gefunden wurde.
2. Links die Streckenliste. Eine Strecke anklicken: ihre Assets werden geprüft. Beim ersten Mal wird einmalig der Asset-Index aufgebaut.
3. Alles, was Dateien ändert, zeigt vorher eine Vorschau mit Zahlen, fragt nach und legt Sicherungen an.

### Strecke prüfen
- Reiter "Übersicht": Zahlen, Streckendetails, Berichte als CSV.
- "Fehlende Assets": was die Strecke braucht und nicht findet, mit Kachel und Position. Fehlende Scenery-Objekte lassen sich ersetzen oder entfernen.
- "Objekt suchen" und "Alle benutzten Assets mit Kachel": Rechtsklick auf eine Zeile, dann "Ersetzen …" oder "Entfernen …". Es gibt eine Vorschau (Objekte und Kacheln), eine Rückfrage und je Kachel eine nummerierte Sicherung.
- "Werkzeuge": Wetter, Beschreibung, "Gleise heben oder senken" und "Gleistyp tauschen …" (Networks\Tracks.bin, mit Vorschau und Sicherung).
- Rechtsklick auf eine Strecke in der Liste: "Löschen …" (mit Rückfrage, die den Umfang nennt).

### Szenario-Editor
Szenario wählen, Züge und Fahrzeuge ansehen und ändern (umbenennen, drehen, löschen, Fahrzeug tauschen, Wagen beladen, Startzeit, Wetter …). Alle Änderungen, auch an den Eigenschaften, werden nur vorgemerkt und mit Strg+S gespeichert (Strg+Z nimmt die letzte Vormerkung zurück, die Maus auf "Speichern" zeigt die Liste); vor jedem Speichern entsteht eine `.bak`, "Rückgängig" holt sie zurück.

### Fahrzeuge tauschen
Fehlende Fahrzeuge einer Strecke erscheinen im Reiter "Fehlende Fahrzeuge". Ersatz aus den gewählten Providern wählen (mit Vorschaubild, wenn das Fahrzeug eines hat), Vorschau prüfen, schreiben. Tauschregeln "alt → neu" lassen sich auf mehrere Szenarien anwenden.

### Sicherungen
- Dateien mit nummerierter Sicherung: `.bak`, `.bak1` bis `.bak50` neben der Datei. Zum Zurückholen die Sicherung über die Datei kopieren.
- `.MD5`-Dateien neben geänderten Dateien werden gelöscht, das Spiel legt sie neu an.
- Inhalte in `.ap`-Archiven werden nie verändert.

## English

### First steps
1. Settings: enter the RailWorks folder (containing `serz64.exe`, `Assets` and `Content`). The ticks show whether everything was found.
2. The route list is on the left. Click a route: its assets are checked. The first time, the asset index is built once.
3. Everything that changes files first shows a preview with numbers, asks for confirmation and makes backups.

### Checking a route
- Tab "Overview": numbers, route details, CSV reports.
- "Missing assets": what the route needs and cannot find, with tile and position. Missing scenery objects can be replaced or removed.
- "Find object" and "All used assets with tile": right click a row, then "Replace …" or "Remove …". You get a preview (objects and tiles), a confirmation and a numbered backup per tile.
- "Tools": weather, description, "Raise or lower track" and "Swap track type …" (Networks\Tracks.bin, with preview and backup).
- Right click a route in the list: "Delete …" (with a confirmation that names the scope).

### Scenario editor
Choose a scenario, view and change trains and vehicles (rename, flip, delete, swap a vehicle, load wagons, start time, weather …). All changes, properties included, are only queued and saved with Ctrl+S (Ctrl+Z takes the last one back, hovering "Save" lists them); a `.bak` is made before every save and "Undo" restores it.

### Swapping vehicles
Missing vehicles of a route appear in the tab "Missing vehicles". Pick a replacement from the chosen providers (with a preview picture where the vehicle has one), check the preview, write. Swap rules "old → new" can be applied to several scenarios.

### Backups
- Files with a numbered backup: `.bak`, `.bak1` up to `.bak50` next to the file. To restore, copy the backup over the file.
- `.MD5` files next to changed files are deleted; the game creates them again.
- Content inside `.ap` archives is never changed.

## Datei per Doppelklick öffnen / Open files by double click

Windows: Rechtsklick auf die Datei, „Öffnen mit“, `OpenTS-Tools.exe` wählen. Die Datei öffnet sich im Editor.
Windows: right click the file, "Open with", choose `OpenTS-Tools.exe`. The file opens in the editor.
