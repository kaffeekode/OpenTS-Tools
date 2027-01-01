# What's new

## 2027.01.01

### Fixed
- The text of the message bar after saving sat higher than its buttons.
- Changing the weather of a scenario or route now also enables the weather's provider. Before, the game fell back to the default weather unless the provider was already enabled. For a scenario or route changed earlier: choose its current weather once more and save.

## 2026.12.29

### New
- Train sets under Rolling stock: save your own vehicle sequences with a name and assign routes; all installed consists are listed there by themselves, editing one makes your own copy
- Put a train set into a scenario: replace selected vehicles, a whole train or several trains, with a before/after preview; sets standing in a train get a violet frame
- Right-click a train or selected vehicles in a scenario to save them as a train set
- "Replace with a train set" suggests up to five fitting train sets at the top of the list
- The first choice of providers now lets you pick single packages of a provider

### Improved
- Weather of routes and scenarios: the search also understands a pasted path (Provider\Product\Weather\Name.xml, also partial)

### Fixed
- "Missing assets": "Occurrences" did not open when several assets were missing
- Weathers installed later were missing from the list until it was read again, and were reported as not found
- The weather list opens at the current weather
- The route weather always preselected the first entry of the list instead of the current weather, and the selection carried over to the next route
- A weather of a provider or product with & in its name was not recognised and was written incorrectly
- Long messages after saving were cut off on the right
- Before saving, “turned” was not always right for new and replaced vehicles
- After swapping or inserting, the saved driven locomotive could be one the train did not have
- Deleting the vehicle new ones are inserted behind left the new ones turned the wrong way
- After changes to the player's train the scenario menu sometimes named the wrong vehicle as locomotive
- Deleting or swapping a vehicle that a driver instruction names now warns before saving and lists the affected orders; with new numbers, such vehicles keep theirs
- Choosing a repainted vehicle's base vehicle now removes the repaint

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
