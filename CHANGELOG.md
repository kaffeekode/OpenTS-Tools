# What's new

## 2026.12.29

### Improved
- Weather of routes and scenarios: the search also understands a pasted path (Provider\Product\Weather\Name.xml, also partial)

### Fixed
- "Missing assets": "Occurrences" did not open when several assets were missing
- Weathers installed later were missing from the list until it was read again, and were reported as not found
- The weather list opens at the current weather
- The route weather always preselected the first entry of the list instead of the current weather, and the selection carried over to the next route
- A weather of a provider or product with & in its name was not recognised and was written incorrectly

## 2026.12.26.2

### Fixed
- An empty archive of another format was reported as unreadable
- "Missing assets": the replacement field is only shown when something is missing
- Replacing assets in routes: objects with umlauts or & in their name were not found
- "Missing assets": replace and remove now show a preview, the result and every tile that was not changed, with the reason. Where it cannot work (only in .ap, network files, RouteProperties) the row says so; track types lead to "Swap track type"
- Replacing found nothing when the RailWorks folder was entered with /
- The route is checked again after replacing; a tile changed out of an .ap no longer counts as missing
- One unreadable file no longer aborts the route check; it is named instead
- When a file could not be written, "restoring failed" was reported although nothing had changed

## 2026.12.26

### Improved
- The installed assets are read faster at startup

### Fixed
- Vehicles and objects in linked folders (moved to another drive) were reported as missing
- Archives that cannot be read are now named instead of being skipped silently
- "Check missing" in the consist builder reported everything inside .ap archives as missing
- Stop, arrival and work order times were wrong when a train's stored start time differs from the scenario's. If you edited such a timetable before, please check it
- The chosen RailWorks folder and language were forgotten at every restart, also after an update. Please set them once more
- Saving in the consist builder removed data from saved consists you had not changed
- Saving in the consist builder could delete saved consists: without loading first, or after "Save as Named Consist"
- Saved consists now load by themselves when the section is opened
- After changing the scenario start or a train's start, AI trains ran at the wrong times. They now keep their clock times unless you shift them along; a change that does not fit is refused. If you have saved a scenario like this before, please check it

## 2026.12.25

### New
- A window at start tells you about a new version: update now or close
- Find scenarios faster in the game: hide the routes you are not driving and bring them back any time; nothing is deleted
- Interface size 100 to 150 % in the settings (also Ctrl + and Ctrl -)

### Fixed
- Unreadable text with Windows in light mode; better contrast throughout
- Vehicles could get lost or come back when exchanging and deleting them
- "Manage providers": buttons were cut off, the list now uses the whole window height
- Single packages of a ticked provider can be unticked again
