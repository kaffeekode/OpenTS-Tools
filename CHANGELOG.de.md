# Was ist neu?

## 2027.01.01

### Behoben
- Der Text der Meldung nach dem Speichern saß höher als die Knöpfe.
- Beim Wetterwechsel in Szenarien und Strecken wird jetzt auch der Anbieter des Wetters freigeschaltet. Vorher fiel das Spiel auf das Standardwetter zurück, wenn der Anbieter noch nicht freigeschaltet war. Bei früher geänderten Szenarien und Strecken: das eingestellte Wetter einmal erneut auswählen und speichern.

## 2026.12.29

### Neu
- Verbände unter Rollmaterial: eigene Fahrzeugfolgen mit Namen speichern und Strecken zuordnen; alle installierten Consists stehen dort von selbst zur Auswahl, beim Bearbeiten entsteht eine eigene Kopie
- Verbände ins Szenario einsetzen: ausgewählte Fahrzeuge, ganze oder mehrere Züge ersetzen, mit Vorschau vorher/nachher; bekannte Verbände im Zug sind lila umrandet
- Per Rechtsklick auf einen Zug oder ausgewählte Fahrzeuge im Szenario lässt sich daraus ein Zugverband speichern
- „Durch Verband ersetzen“ schlägt oben in der Liste bis zu fünf passende Verbände vor
- Bei der ersten Anbieterwahl lassen sich jetzt auch einzelne Pakete eines Anbieters wählen

### Verbessert
- Wetter von Strecken und Szenarien: Die Suche versteht auch einen eingefügten Pfad (Anbieter\Produkt\Weather\Name.xml, auch Teile davon)

### Behoben
- „Fehlende Assets“: „Vorkommen“ ließ sich bei mehreren fehlenden Assets nicht aufklappen
- Später installierte Wetter fehlten in der Liste bis zum neuen Einlesen und wurden als nicht gefunden gemeldet
- Die Wetterliste öffnet sich beim aktuellen Wetter
- Beim Streckenwetter war immer der erste Eintrag der Liste vorausgewählt statt des aktuellen Wetters, und die Auswahl blieb bei der nächsten Strecke stehen
- Ein Wetter eines Anbieters oder Produkts mit & im Namen wurde nicht erkannt und falsch geschrieben
- Lange Meldungen nach dem Speichern wurden rechts abgeschnitten
- Vor dem Speichern stimmte „gedreht“ bei neuen und ersetzten Fahrzeugen nicht immer
- Nach Tauschen oder Einfügen konnte als gefahrene Lok eine gespeichert werden, die es im Zug nicht gab
- Wurde das Fahrzeug gelöscht, hinter dem neue eingefügt werden, standen die neuen danach verdreht
- Das Szenariomenü nannte nach Änderungen am Spielerzug manchmal das falsche Fahrzeug als Lok
- Wird ein Fahrzeug gelöscht oder getauscht, das ein Fahrauftrag nennt, warnt das Programm jetzt vor dem Speichern und nennt die Aufträge; bei neuen Nummern behalten solche Fahrzeuge ihre
- Die Wahl des Grundfahrzeugs bei einem lackierten Fahrzeug (Reskin) entfernt jetzt die Lackierung

## 2026.12.26.2

### Behoben
- Ein leeres Archiv in einem anderen Format wurde als nicht lesbar gemeldet
- „Fehlende Assets“: Das Ersatz-Feld erscheint nur noch, wenn etwas fehlt
- Asset ersetzen in Strecken: Objekte mit Umlauten oder & im Namen wurden nicht gefunden
- „Fehlende Assets“: Ersetzen und Entfernen zeigen jetzt Vorschau, Ergebnis und jede nicht geänderte Kachel mit Grund. Wo es nicht geht (nur in .ap, Netzdateien, RouteProperties), steht das dabei; Gleistypen führen zu „Gleistyp tauschen“
- Ersetzen fand nichts, wenn der RailWorks-Ordner mit / angegeben war
- Nach dem Ersetzen wird die Strecke neu geprüft; eine geänderte Kachel aus einem .ap gilt nicht mehr als fehlend
- Eine nicht lesbare Datei bricht die Streckenprüfung nicht mehr ab, sie wird genannt
- Ließ sich eine Datei nicht schreiben, wurde fälschlich „Wiederherstellen fehlgeschlagen“ gemeldet

## 2026.12.26

### Verbessert
- Die installierten Assets werden beim Start schneller eingelesen

### Behoben
- Fahrzeuge und Objekte in verknüpften Ordnern (auf ein anderes Laufwerk verschoben) galten als fehlend
- Nicht lesbare Archive werden jetzt genannt statt still übersprungen
- „Fehlende prüfen“ beim Zugverband-Bau meldete alles aus .ap-Archiven als fehlend
- Halte-, Ankunfts- und Auftragszeiten waren falsch, wenn die Startzeit eines Zuges von der des Szenarios abweicht. Hast du so einen Fahrplan schon bearbeitet, prüfe ihn bitte
- Der gewählte RailWorks-Ordner und die Sprache gingen bei jedem Neustart verloren, auch nach einem Update. Bitte einmal neu einstellen
- Speichern beim Consist-Bauen entfernte Daten aus gespeicherten Consists, die nicht geändert wurden
- Speichern beim Consist-Bauen konnte gespeicherte Consists löschen: ohne vorheriges Laden oder nach "Save as Named Consist"
- Gespeicherte Consists werden beim Öffnen des Bereichs von selbst geladen
- Nach dem Ändern der Szenario- oder Zug-Startzeit fuhren KI-Züge zu falschen Zeiten. Sie behalten jetzt ihre Uhrzeiten, außer du verschiebst sie mit; was nicht mehr passt, wird abgelehnt. Hast du so ein Szenario schon gespeichert, prüfe es bitte

## 2026.12.25

### Neu
- Gibt es eine neue Version, meldet sich beim Start ein Fenster: jetzt aktualisieren oder schließen
- Aufgaben im Spiel schneller finden: Strecken, die du gerade nicht fährst, lassen sich ausblenden und zurückholen; gelöscht wird nichts
- Anzeigegröße 100 bis 150 % in den Einstellungen (auch mit Strg + und Strg -)

### Behoben
- Unlesbare Schrift, wenn Windows auf hell steht; insgesamt bessere Kontraste
- Fahrzeuge konnten beim Tauschen und Löschen verloren gehen oder wiederkommen
- „Anbieter verwalten“: Knöpfe waren abgeschnitten, die Liste nutzt jetzt die ganze Fensterhöhe
- Unterpakete eines angehakten Anbieters lassen sich wieder einzeln abwählen
