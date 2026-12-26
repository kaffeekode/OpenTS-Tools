# What's new

## 2026.12.27

### Fixed
- An empty archive of another format was reported as unreadable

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
