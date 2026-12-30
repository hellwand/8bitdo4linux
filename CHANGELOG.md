# Changelog

All notable changes to this project are documented in this file. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.5.0] - 2026-12-30

### Added

- "Repair a Controller" in the main menu, and on the start page: for a controller that does not start any more. It
  shows how to get it into its boot mode (hold LB and RB while you plug the cable in), looks at its firmware, and then
  starts it again or installs 8BitDo's 1.09 or 1.10 with its own download. So far this was only possible with
  `8bitdo4linux firmware recover`. Tried once on a real controller, which was **not damaged** (#111).
- Page Overview: pressed buttons, triggers and stick movement light up in the picture in X-input mode too, as they
  already did in D-input mode and on the page Buttons. It shows what the active profile makes of them, and the text
  below names that profile: P1, P2, L4 and R4 show up as what they are mapped to (#147).
- Page Lighting: each color wheel has a text field for the color as a hex value (`#RRGGBB`, `RRGGBB` or `#RGB`), also to
  copy it. The controller gets exactly the value that you type, and the field shows what is really sent, with the
  brightness in it. If the color is brighter than the brightness slider, the slider moves up to it and the other colors
  keep their light. It works for the profile colors, the lights of the Custom effect and the ring light (#149, thanks
  @Breinich).
- Page Motion: the picture shows how the sticks move, so you can try the tilting right there.

### Changed

- Page Profiles: a button "Edit" in each profile opens it, in place of the small arrow, and the menu with the three dots
  is the last one in the row. A click on the row still works.
- Page Profiles: "Keep active" is called "Make permanent" now. It is there for a profile that is only active until the
  controller is switched off.
- Deleting a profile: "Keep a copy on this computer" starts as you left it the last time.
- Page Lighting: in a wide window the Home LED is on the left, below the effect, so the page is shorter.

### Fixed

- Page Lighting: the list of the effects no longer moves when you choose Custom or leave it.
- Daemon: after switching to another user or logging out, the programs of the first user no longer see or change the
  controller. Before, the session was only checked when a program connected (#119).
- Daemon: members of the group of `--group` are let in as well if the group comes from SSSD, LDAP or systemd-homed, and
  the log says when the group does not exist (#120).
- Daemon: a slow or ended login session no longer holds up or refuses other connections (#121, #124), and an internal
  error no longer uses up a place for connections (#122).
- Daemon: a wrong `--socket` no longer deletes a file that is not a socket (#123).
- Page Lighting: in the narrowest window the two color wheels are one below the other. Before, the right one was cut off
  (#108).

## [0.4.1] - 2026-12-26

### Changed

- Page Lighting: the effects of the ring light are in the same list as 8BitDo's, and the settings of the chosen one are
  shown next to it. The second list "Extra effect" and the button "Switch Off" are gone: choosing an effect of 8BitDo's
  switches the ring light off. An effect of the ring light still needs "Switch On" or "Save" (#116).

## [0.4.0] - 2026-12-26

### Added

- Page Firmware: the installed versions of the controller and the dongle, whether the firmware equals the original
  from 8BitDo (it is only read), and a check for a newer version with its release notes. The check asks 8BitDo's
  server, only when you press the button, and sends nothing about you or the controller (#19).
- Page Firmware: "Update" installs a newer version that the app knows, and the menu next to the installed version installs
  one again or goes back to an older one. The app downloads 8BitDo's own file from 8BitDo's server, checks that it is the
  known one, and says before what to connect and what to do if it fails. It can be cancelled until the
  installation begins. Tried on a controller with the command below; **not tried on a real dongle yet** (#20).
- Command line: `8bitdo4linux firmware` shows the firmware versions of the controller and the dongle, and
  `firmware --compare` tells whether they run 8BitDo's original firmware (controller 1.09 and 1.10, dongle 1.04 and
  1.06). It only reads. A match is no proof, and the controller's second chip is not covered
  (#19).
- Command line: `8bitdo4linux firmware install <file>` installs an unmodified firmware file of 8BitDo on the controller
  (with the cable) or on the dongle (controller 1.09 and 1.10, dongle 1.04 and 1.06). Without `--confirm` it only checks
  whether that is possible. Tried on a controller; **not tried on a real dongle yet**. The command
  downloads nothing (#20).
- Command line: `8bitdo4linux firmware recover <file>` installs 8BitDo's firmware on a controller that does not start any
  more, from its bootloader (hold LB and RB while you plug the cable in). Without a file it starts a controller again that
  is in the bootloader with its firmware intact. Without `--confirm` it only looks. For the controller only, not for the
  dongle. **Not tried on a device yet** (#111).
- App: "Extra functions" on the page Firmware puts the functions described below into 8BitDo's firmware 1.10, or takes
  them out again. With the switch-off time in it, the page Maintenance has "Switch off after", which is saved at once.
  With the other two, the page Lighting has "Ring light" (effect, speed, brightness, colors, off) and "Home LED"
  (brightness), each with its own "Save", and says if there is a newer version of them. The page follows the star button
  on the controller and keeps what you have not saved. It is not 8BitDo's firmware any
  more, and the way back if the controller does not start with it was not tried yet (#91).
- Command line: extra functions for the controller. `8bitdo4linux firmware install <file> --with switch-off` puts a
  small change of this project into 8BitDo's firmware 1.10, on your computer, and installs it. After that
  `8bitdo4linux settings switch-off set 30` chooses after how many minutes without a button the controller switches
  off: 1 to 109, or `never` (8BitDo's firmware: always 15). Installing the file without `--with` takes it out again.
  It was installed on one controller and works with the cable, over 2.4 GHz and over Bluetooth. This is not 8BitDo's
  firmware any more, and if the controller does not start with it, the way back is `firmware recover`, which was not
  tried yet. The value is not part of a backup, and `reset` leaves it (#91).
- Command line: two more extra functions, alone or together with the others. `--with home-led`, then `settings
  home-led set 40`, sets the brightness of the Home LED in percent, down to dark. `--with rings`, then `settings rings
  set rainbow|comet|sparks|battery|sticks` with `--speed`, `--brightness`, `--color` and `--color2`, shows new effects
  on the lights around the sticks: all colors going around, a light that runs through both rings, short flashes at
  random places, the battery, or what you move and press. `settings rings off` brings the controller's own effect back.
  Once a ring light is stored, the star button on the controller goes through all effects: Dynamic, Fire Ring, Custom,
  Off, Rainbow, Comet, Sparks, Battery, Sticks. After 5 minutes without input the ring light breathes, also with the
  cable. Both functions were installed on one controller. The Home LED works with the cable and over Bluetooth; over
  2.4 GHz only an older version of it was tried. The ring light works with the cable; over
  Bluetooth and 2.4 GHz only older versions of it were tried, and **its breathing was not tried there** (#91).
- Command line: `8bitdo4linux settings extra repair --confirm` erases a setting of an extra function of which only a part
  was written, because the power went, and keeps the others. Until then none of them can be changed (#91).

## [0.3.0] - 2026-12-24

### Added

- Buttons: what you press on the controller lights up in the picture, also the triggers, by how far they are
  pressed, and the direction of the sticks. The controller reports the result of the mapping, so a button
  that acts as another lights up as that one. Share does not light up: the controller does not report it (#99).
- Back up the whole controller into one file and restore it: all three profiles with their macros, which one is
  active, and the lighting effect. In the app on the page Maintenance, on the command line with `backup` and
  `restore`. Before restoring, the file is checked and you see what will be replaced; what is replaced is kept on this
  computer first. After an interruption you are told which profiles are done, and restoring again repairs the rest.
  Pairings and calibration are not in the file (#100).
- D-input mode (switched on with B held): the controller shows up there too, with its battery, also in the desktop, and
  its live view, which has P1, P2, L4 and R4 as buttons of their own. The daemon only reads in this mode; settings need
  X-input mode, and the app and the command line say how to get back to it. `8bitdo4linux input --motion` adds
  the motion sensors. Over the dongle only; cable and Bluetooth were not tried in this mode (#101).
- P1, P2, L4 and R4 can press several buttons together: choose "Several buttons…" in the list of functions, for
  example for A + B (#96).
- Macro editor: "Repeat until the button is pressed again", also for the macros on this computer (#97).
- Sticks and Triggers: a switch that swaps the left stick and the D-pad (#98).

### Changed

- Without a controller, the app opens with a picture of the controller and one line on what to do, instead of
  two empty lists. "Profiles and macros" opens the profiles and macros on this computer on a page of their
  own. It is also there while the daemon does not run (#104).
- Lighting: the picture of the controller shows Fire Ring turning, with your colors, brightness and speed,
  as measured on a controller. With reduced animations in the desktop settings it stands still (#102).

### Fixed

- Buttons: in a window about 1100 pixels wide, the right column was cut off. The page Overview was too
  in very narrow windows.
- Lighting: "Off" writes the value that the star button on the controller uses. The old one probably left the
  rings of the Wuchang edition lit (#107).
- A button that presses several others at once, set up with another program, is shown as "A + B" instead of
  "Unknown (0x3000)" in the app, and as `A+B` by `profile get` (#96).
- Macros that repeat without end are shown as such also if they come from the vendor app; those read "repeats
  4294967295×". Editing one keeps that, and if saving it breaks off, writing it again no longer makes it play
  only once (#97).
- The macro editor offers up to 255 repeats: the controller plays a macro with a higher number without end (#97).

## [0.2.0] - 2026-12-23

### Added

- Macro editor: record a macro from the controller or build it step by step, with buttons, triggers,
  stick directions and the length of each step. Macros on the controller can be edited, deleted and
  saved as a file; importing a file opens it in the editor (#24).
- While recording a macro, every press, release and pause appears in the list as it happens, with the
  running time of the newest step (#80).
- Buttons: the macros of the profile are in the list of functions of every button that can start one.
  Choosing one takes it from the button it was on; choosing a normal function keeps the macro, without
  a start button. The macro editor can save macros without a start button too (#84).
- Macros on this computer: keep any number of macros next to the four of a profile. Create, edit, rename,
  import, export and delete them, also without a controller, and add one to a profile on its Macros page.
  The Buttons page offers them too; Apply copies the chosen one, as it is then, into the profile if there is
  room. If a name is taken, a new macro gets a number, and the message says so (#86).
- Profiles on this computer keep their macros. Saving a profile from the controller reads them, putting
  it on the controller writes them, and they can be edited without a controller. If not all of them could
  be saved to the controller, the app says so and lists them as incomplete. Files of earlier versions
  still open (#86).
- Reset, Delete and replacing a profile on the controller keep a copy of what is lost on this computer
  first, with its macros. This is on by default. If the copy cannot be saved, nothing is changed, and a
  copy that is already there is not saved twice (#85).
- `macro delete <slot> <index>` in the CLI and the daemon.
- The live input (`input`) also reports the pressed buttons and the time of each change.
- Builds that are not a release show it: `0.1.5-dev (fc4d272)` instead of the plain version in the app,
  the command line and the daemon, and a striped header bar in the app (#83).
- `settings set --live` and `--no-commit` try out a setting without a write to the controller's flash;
  `settings commit` saves it (#79).
- The app says so when the running daemon is a different build, for example after an update without a
  restart of the service (#83).
- Vibration: feel each motor at the level its slider shows, before saving it. Hold LT for the left motor,
  RT for the right one or both together, on the controller or with the buttons of the page. This also
  works for a level above the saved one and for a motor saved as off (#79, #81).
- `rumble hold` in the daemon's socket: runs the motors until it is not repeated any more, with `--full`
  as if the highest level was saved (#81).
- Profiles that are only on this computer can be opened and edited like the ones on the controller,
  also without a controller. Nothing is written to the controller until you choose "Put on
  controller" (#82).
- Lighting: a picture of the controller shows the colors of the Dynamic and Fire Ring effects (#82).

### Changed

- Lighting: colors, brightness and speed reach the controller while you drag, also in the color wheels,
  and are saved to its flash memory once, a few seconds after the last change or when you close the app,
  instead of after every change. The status bar says when they are saved (#79).
- Stopping the daemon saves such changes first.
- The status bar no longer flickers with every read and save. Connection and battery, the message about
  your changes, and Revert and Apply each have a fixed place. Only what takes longer than half a second
  shows a thin progress line and turns the page grey. A failed save stays in the bar until it is
  dealt with, also when you go to another page (#89).
- Lighting of a profile on this computer is saved one and a half seconds after the last change, or when
  you leave it, so that the bar does not switch between "Not saved yet" and "Saved" while you try
  things out (#89).
- **Choose a profile first, then edit it (#82).** A controller opens with its profiles. Opening one
  makes it the active profile (without writing to the flash) and shows its pages: Buttons, Sticks &
  Triggers, Vibration, Macros, Lighting and Motion. Its name is always above them. Overview, Firmware
  and Maintenance are under "Controller".
- The list of profiles says when a profile is active only until the controller is switched off, as after
  opening it, and "Keep active" saves that choice (#103). The daemon tells whether it is saved
  (`profiles.active_saved` in its state), so this is also right after a restart of the app.
- If the controller switches to another profile while you edit, the page stays as it is, says so, and
  saves to the profile you opened (#82).
- Leaving a profile with unsaved changes asks once for all pages, and Apply saves all of them. Creating
  and editing macros and the calibration no longer wait for unsaved changes on other pages (#82).
- Empty profiles are created with "Set up" on the Profiles page instead of by their first Apply (#82).
- The app shows its version as `v0.1.5` at the bottom left; the full text is in the tooltip and in
  About (#83).
- Saving a setting and opening a controller are faster: the app and the daemon no longer read the whole
  configuration several times. What was saved is still read back and compared (#78).

### Fixed

- **Over the USB cable, reading or resetting the controller failed now and then** with "no acknowledgement
  (command 41 00)", and the app did not follow the controller's profile and star buttons for a minute.
  The controller leaves about one in ten requests for the lighting effect unanswered; the daemon now asks again.
- **Buttons: A was swapped with B, and X with Y.** Profiles created by the app swapped them in games,
  and the Buttons page showed profiles made with the vendor app as swapped although they were not.
  Measured on the controller. Profiles created with earlier versions still hold the swapped mapping:
  the Buttons page now shows it, and the orange dots reset it.
- Buttons: a button that starts a macro shows the macro instead of its unused mapping, and the
  entries of the dropdowns are no longer cut off.
- A setting changed and put back to the stored value no longer counts as an unsaved change.
- Lighting: every save locked the page for a moment, which took the focus and ended a drag. It saves
  in the background now, and a change made during a save is saved as well.
- The app read everything again and locked the page after each of its own saves. It does that only when
  something else changed the controller: the command line, another program or the controller's own
  buttons. Such a change made while a page had unsaved changes now shows up once they are saved or
  reverted, and saving them no longer undoes it (#78).
- A failed read counted as a change of the controller, so the app could repeat it without end (#78).
- **Macros could overwrite the controller's Bluetooth pairings** with the cable plugged in and the switch
  at BT. Reading and saving macros is refused there now, with the reason. Found in the controller's
  firmware, not seen on a controller; earlier versions with macro commands are affected (#92).
- **A save could put the Bluetooth profiles over the ones for 2.4 GHz** with the cable plugged in and the
  switch at BT: the controller keeps both, and only `profile activate --persist` told it which to write.
  Every save does now. Settings not yet saved when the switch is moved are not carried over into the
  other profiles. Found in the controller's firmware; that the two are kept apart now was checked on a controller (#93).
- **An interrupted save of a macro could leave its button on missing steps**, which the controller plays as
  all buttons held for minutes. The macro is switched off first and only comes back once its steps were
  read back. If saving breaks off, the button does its normal job and the Macros page shows the macro as incomplete, to
  write it again or delete it. Found in the controller's firmware; checked by switching a controller off during a
  save: the button did nothing wrong, and saving again repaired the macro (#94).
- **`profile set` could put a button on macro steps that are not there**, for example when a profile with macros
  was copied to another slot, or on another macro. The JSON of a profile does not contain the steps. If the macro in
  that place has another number of steps, name, repeats or pause, the profile is refused now, with the way to write
  it without its macros. The app was not affected (#103).
- Revert and Discard after a failed Apply only reset the page: the controller could keep the changes and save them
  later. The stored settings are written back now. If that fails too, the app says so, and you can try again or
  leave the page anyway (#103).
- After a failed Apply, a setting put back by hand jumped to the value that had not been saved on the next Apply,
  which then saved it (#103).
- Daemon: after a save that broke off and a restart of the daemon, saving the same settings again was reported as
  saved although they were gone after switching the controller off (#103).
- Daemon: deleting a macro again after the deletion had broken off failed with "has no macro", and the macro came back
  after switching the controller off (#103).
- Daemon: settings from a save without an answer could still be saved a minute later although putting the old ones
  back had been tried and failed too (#103).
- Deleting a macro and the reset no longer erase the steps, only the macro's entry in the profile: nothing
  reaches them any more, and it spares the flash memory (#92).
- Macros: a macro did not start when a place before it in the list was empty, for example after deleting
  the first of two. Saving or deleting a macro, or an Apply on the Buttons page, repairs such a
  profile. The fault and the fix were both checked on a real controller (#88).
- Fields for text and numbers kept the focus after a click elsewhere. A click elsewhere or Enter takes
  the value and leaves the field now, Escape brings back the old one (#87).
- Lighting: the mark on a color wheel was cut off at the edge of the wheel.
- A profile that was copied to another slot with its default name was listed as "Profile 2: Profile 1". It is
  "Profile 2" now; names you gave are kept.
- The message that the controller uses another profile was easy to miss. It has a colored background and
  button now and stays as clear when the window is not in use (#82).
- Buttons: after pointing at another row, the picture goes back to the selected button (#84).
- Labels and values were cut off or cramped in the macro editor, on Sticks & Triggers and on Vibration.
- Motion: a stored activation button or stick that the page does not offer was shown as another one, and
  saved as that with any other change. Switching motion control on and off again left an unsaved change (#103).
- Apply and Revert did nothing if clicked while the controller was still busy with something else. They
  are carried out right after it now (#103).
- Profiles on this computer could not be opened while a connected controller could not be read (#103).
- Calibration: after the controller had disconnected, "Try again" could never work, and it blocked the
  controller for two minutes (#103).
- A macro that repeats without end was shown as repeating once, and saved like that by the app (#103).
- The macro editor saves to its profile again after the controller was away. If that is not possible, the
  macro can be saved to this computer. A new macro no longer takes the place of an incomplete one, and
  closing the window during a recording asks first (#103).
- Macro files of the vendor app: the triggers did not play (RT) or played the wrong one (LT).
- Profiles: creating, renaming, copying or deleting a profile was reported as done even if reading
  it back did not confirm it.

## [0.1.5] - 2026-12-23

### Changed

- Motion is a page of the selected profile now. The page said "Applies to every profile", but each
  profile has its own motion settings, and only those of the active one were shown and changed.

### Fixed

- Motion: with the factory default active, Apply created or changed Profile 3.
- Daemon: used a full CPU core while a calibration was open.
- Daemon: kept asking the controller for its active profile for up to 10 seconds after the last app
  had closed, and without end after a connection broke off with an error.
- Daemon: a controller that came back while the daemon was busy could hang the dongle, because its
  new input devices were not read.
- App: crashed when the controller disconnected with its page open and animations were turned off.
- App: a profile switched on the controller while the app was still reading left the old profile's
  settings on the pages, under the new profile's name.
- Daemon: a client that did not read its replies could block the daemon for all other clients, and
  one user could use up all connections.
- Daemon: an operation that a client had been told had failed could still run later.
- `watch` could miss the state it starts with; `watch` and `input` ended with an error message when
  their output was closed (`| head`).
- `macro upload` into a slot without a profile reported success; it is refused now.
- Lighting: a new effect that the controller did not take was reported as saved.
- Lighting: the wheel for the selected lights kept the old color after another profile was opened.
- Lighting: the factory colors were marked as changed, and resetting a color made it darker than the
  factory setting.
- Lighting: with the brightness turned down very low, the colors lost their hue for good; they come
  back now when it is raised again while the page is open.
- Lighting: leaving the page right after a change asked whether to discard it, and wrote it anyway.
- Library: renaming a profile file without a date gave it an empty one.
- Sticks & Triggers: resetting the dead zone could put it above the outer limit, and Apply failed.
- Calibration: after a failed Save the countdown and the live view stopped, and a disconnect was no
  longer noticed.

## [0.1.4] - 2026-12-23

### Added

- The app shows its version at the bottom of the controller list and of the sidebar, also without a
  controller.
- Lighting editor: Dynamic and Fire Ring get their effect and background colors, Fire Ring its speed
  (1 to 15), and Custom colors each of the 24 lights on a picture of the two stick rings (click,
  Ctrl+click, select all), with sync left and right and copying one ring to the other (#67). The
  light layout was measured on the controller: light 1 at the bottom, then clockwise.
  A brightness slider darkens or lightens all colors of the profile together, as the vendor app's
  does (the controller stores no separate brightness).
  Like the vendor app, the page saves each change by itself right after it (no Apply), so the
  controller shows it at once.
  Each color has its own color wheel on the page, with the vendor app's seven pure colors as
  presets: the GTK palette mixes in other channels, which the lights show as pale tints.
- Profile library: keep profiles on the computer, independent of the controller's three slots.
  Save a slot to the library, put a saved profile into any slot later, rename, delete (to the
  trash), import and export them as files. Files are JSON as `8bitdo4linux profile get --json`
  writes them; macros are not kept, as when copying between slots (#68).

### Fixed

- Overview: the right column was cut off in windows between about 1025 and 1200 pixels wide.
- Lighting colors belong to a profile: the page edits the profile you are editing (with the profile
  menu like the other per-profile pages) instead of one fixed slot. The effect itself stays one
  setting for every profile, as tested on the controller (#66).
- Calibration over the 2.4 GHz dongle: saving worked all along, but the controller's firmware
  answers with its status in place of the command byte (`02 04 04 00 05 00`), so the daemon took
  it for no answer at all. That layout is recognised now, and the app no longer asks for the USB
  cable (#57; saved over the dongle on the hardware).

## [0.1.3] - 2026-12-23

### Added

- Overview shows the active profile (or "Factory default"); it follows the controller's own profile
  button.
- Main menu (the "hamburger" button at the end of the controller list's header and of the device
  sidebar's header) with Keyboard Shortcuts and About 8BitDo4Linux (version, developer, website,
  issue tracker, license, and the note that the app is unofficial). Shortcuts: Ctrl+S Apply and
  Ctrl+Z Revert on the visible page (only while it has unsaved changes and no write is running),
  Ctrl+Q Quit (still asks before dropping unsaved changes), Ctrl+? or Ctrl+/ for the shortcuts
  window (#34).
- Screen readers: the "active" check on the Profiles page and in the Active menu is hidden from
  assistive technology on inactive rows (it was only transparent and still announced "Active on the
  controller"); the orange "differs from the factory setting" dots and the sidebar's unsaved dots
  have an accessible name instead of only a tooltip (#34).
- The app follows a profile switch made with the controller's own profile button: the active mark in
  the header menu, the Profiles page, the status bar and the live caption change within a few
  seconds. While at least one client watches (`watch`, as the app does), the daemon reads the active
  slot every 3 s (the short `profile active` read) and sends a state event when it changed; never
  during or right after another operation or a calibration, and not at all without watchers (#36).

### Changed

- Buttons: pointing at a button in the picture lights its row, as pointing at a row already lit the
  button in the picture. Hover is drawn in a neutral colour (row and picture), the selection in the
  accent colour, so the two are told apart. "Nothing (disabled)" is now "Disabled", so it is not cut
  off next to the paddle names.
- Sticks & Triggers, Vibration, Lighting and Motion mark every setting that differs from the
  factory setting with the same orange dot as the Buttons page; the dot is a button that resets the
  row to the factory setting (dead zones, limits, inversions and swaps, motor strength, the custom color, motion
  switch, mode, sensitivity and dead zone). Not marked, because the model has no factory value the
  row can show: the lighting effect, "Steers" and the activation button (#56).
- Consistent page layout: Overview, Profiles, Vibration, Lighting, Motion, Macros and Maintenance
  use the width of the window (two columns from about 760 sp, one centred column otherwise)
  instead of a 575 px strip; the decorative picture on Vibration and Lighting is gone, on Motion it
  marks the stick that follows the tilt. Buttons: shorter names ("L3 click", "P1 (right paddle)")
  so nothing is cut off or wraps at 1200x800, and the back view is lettered P1/P2 like the list.
  Sticks & Triggers: the dead zone and outer limit explanation moved into the group descriptions,
  sliders grow. Maintenance has the groups Calibration and Reset; Lighting and Motion say "Applies
  to every profile."; the sidebar order is Overview, Profiles, Buttons, Sticks & Triggers,
  Vibration, Macros, Lighting, Motion, Firmware, Maintenance; the row reset button is a clear icon
  with the tooltip "Reset to factory setting" (#29).
- Wording: an empty slot is "Profile 3 (empty)" and no profile is "No profile (factory settings)"
  everywhere; the delete dialog names the profile; the macro import names the 8BitDo Ultimate
  Software and says "Import" throughout; Motion texts explain their ranges; the Firmware page
  shows the installed version; the "daemon not running" page has the start command selectable with
  a Copy button; no space before "%"; American spelling ("color") (#30).
- Calibration wizard: the covered range of both sticks and the pressed trigger bars are drawn live
  while moving, and Save is enabled only after both sticks and the calibrated triggers reached the
  edge. Closing the window while the resting position is measured ends the session. The intro uses a
  controller icon, no duplicate title, fits without scrolling and has Cancel in the header (#32).
- Live view: the active profile's saved dead zone and outer limit are drawn solid, the values of the
  sliders (unsaved, or another profile) dashed, only where they differ (#33).
- The device header has one profile menu instead of "Active: …" and "Editing: …": the button shows
  the profile you are editing ("Profile 1: GTA", "Profile 3 (empty)"); the list marks it with a
  check mark and the profile the controller uses with "Active", and offers "Activate Profile N" for
  a saved profile that is not active ("Active: No profile (factory settings)" when none is). Switching
  still asks first when it would drop unsaved edits. The menu shows on the pages that edit one
  profile; Profiles activates any profile from every row (#28). When you edit a profile that is not
  the running one, the button says so ("Profile 1 (not active)"); when you edit the running one and
  switch profiles on the controller with nothing unsaved, editing moves to the new profile. "Factory
  default" (no profile active, formerly "No profile (factory settings)") is in the menu too: it
  cannot be edited, a click activates it.

### Fixed

- `profile list` shows a slot with a profile but no name as "(no name)", not "(empty)".
- The Lighting page follows the controller's star button: the daemon reads the LED effect with the
  active profile every few seconds while the app is open. Not checked on the hardware yet: that
  the extra read still lets the controller power off on its own (the profile read alone does). The controller's "off" (6, its colour
  variant's value) reads as Off instead of an unknown value.
- Calibration needs the USB cable: over the 2.4 GHz dongle the controller's answer to "save" never
  arrives (seen on the hardware; over the cable the same calibration saved), so the wizard asks for
  the cable and names the controller's own button combination instead (#57). A failed save is shown
  in the wizard, not as a message left behind in the main window. The covered range and the live
  dot stay on the stick's circle (diagonals report up to 1.41 and spilled out of it).
- Switching the controller on while the app is open loads it instead of showing "The controller is
  busy". The daemon lets requests wait out the short quiet time after a controller links, and the
  idle auto-off no longer counts as a drop caused by a query (with the active-profile poll every
  auto-off did, so the quiet time after the next power-on grew each time). Until the profiles are
  read, the Profiles page shows no rows instead of every check mark and button at once.
- The About and Keyboard Shortcuts windows, dialogs and the calibration window carry the app's id
  (`io.github.hellwand.EightBitDo4Linux`) and name instead of the binary name, so window-manager
  rules for the app apply to them too. The main window opens at 1200x800, the size the pages are
  laid out for.
- The controller picture lights the profile LEDs as the controller does: profile 2 is LEDs 1 and 2,
  profile 3 all three (checked on the hardware; it lit only the profile's own LED).
- The Sticks & Triggers sliders stop where the other one is (dead zone at the outer limit, limit at
  the dead zone) instead of failing on Apply. Motion: "Steers" no longer offers "Off" while motion
  control is on (the switch covers it; a profile with motion off still shows "Off"). The macro upload
  dialog keeps Upload disabled until the name is valid and marks the entry, so the chosen file is not
  lost (#31).

## [0.1.2] - 2026-12-22

The desktop app fits a 1200x800 window and gets a live stick view. Tested on a real Ultimate 2
Wireless through its 2.4 GHz dongle: the live stick and trigger view, Activate from the live view,
button mapping from the new list, the picture/list highlighting, the unsaved-changes dialog (profile
switch, window close), the status bar, one-click Back, and `reset` (clears all profiles, ends with
"No profile", lighting back to the factory effect).

### Added

- Live stick view on the Sticks & Triggers page: a circle per stick with the current position as a
  dot and the page's dead zone and outer limit as rings, and both triggers as bars with their start
  and end marks. The positions are what games see with the active profile (the controller applies
  dead zone and outer limit itself). One line at the top of the page names that profile, says when
  another one is being edited and offers to activate it, says that unsaved changes show only after
  Apply, and that "No profile" means the controller's factory settings. New daemon request
  `input watch` (CLI `8bitdo4linux input`) streams the positions (#17).

### Fixed

- Going back from a controller to the list takes one click again, and there is only one Back button.
  Both header bars showed one; each click first went to the sidebar's split view, which only hid
  its content (not visible while side by side), so the second click went back. The content header
  shows its Back button only when the window is narrow and the sidebar is a page of its own. The
  sidebar header shows the model ("Ultimate 2 Wireless") with "8BitDo" below it instead of a cut-off
  "8BitDo Ultimate …"; the full name is the tooltip. With exactly one controller, the app opens it
  directly instead of a list with one row; after going back to the list it stays there (#40).
- The page no longer jumps while the controller is written. The progress bar at the top and the
  "Unsaved changes" bar at the bottom are replaced by one status bar of constant height at the bottom
  of the device view: the idle line (active profile, connection, battery), "Unsaved changes on <page>"
  with Revert and Apply, the progress of a running write, and "Saved to the controller." for a few
  seconds after a successful write (instead of the toast; errors and warnings stay toasts). The bar is
  raised like the header bar, so it stands out from the page. Screen
  readers announce the changing text (#37).
- Scrollbars in the app are always visible instead of overlay scrollbars that only appear while the
  pointer moves, so a page that continues below the window edge is recognisable (#15).
- "Calibrate sticks and triggers" was offered twice (Overview and Sticks & Triggers). Calibration and
  "Reset to defaults" now have their own last sidebar page, Maintenance (#18).
- Unsaved edits are no longer lost without warning. Switching the profile you are editing, Back to the
  controller list and closing the window ask first ("Discard unsaved changes?", naming the pages,
  with Apply when one page has changes). Apply on one page keeps the unsaved edits of the others,
  and the Unsaved bar and sidebar dot go away together with the "Saved" message. While the app
  writes or reads, the Apply bar, the Editing dropdown and the Active menu are disabled. A
  controller that disconnects with unsaved edits leaves the message "Controller disconnected.
  Unsaved changes were not written." (#26).
- Buttons page: the arrow keys step through the picture button by button and Enter or Space moves
  to that button's dropdown; screen readers hear the selected button and what it acts as. The list's
  "differs from the factory setting" dots are the same orange as the picture's in the light theme
  too. Slider values (for example "30 %") are no longer dimmed, so they are readable in light mode
  (#27).

### Changed

- Sticks & Triggers fits a 1200x800 window without scrolling: left stick, right stick and triggers in
  three columns from about 1100 px wide, with the stick swap under the sticks; two columns (triggers
  below) on medium windows, one column on narrow ones. The live views replace the controller picture
  on this page and grow with the window. The trigger rows are titled LT/RT so the two pairs can be
  told apart (#16, #17). The other pages are short and stay in one column.
- Narrower sidebar with lower rows on every device page, and the header fits narrow windows: the
  "Active" menu and the profile you are editing are shortened with "…" when space runs out (full
  text in the tooltip and the list) (#17).
- Buttons page: the list is the editor. Every button has its own "Acts as" dropdown (with a reset
  button when it differs from the factory setting), so all mappings are visible at once. The groups sit in
  two columns next to the controller picture, which grows with the window; a 1200x800 window shows
  everything without scrolling. Clicking a button on the picture selects and focuses its row; hovering a
  row marks the button on the picture (#23).

## [0.1.1] - 2026-12-22

Bugfix release. The fix for #3 was checked on the real controller; #4 and #5 were checked in the
app against the test daemon.

### Fixed

- Deleting the active profile now switches the controller to "No profile" in the same flash commit,
  so a profile created later in that slot does not silently become active; `reset` ends with
  "No profile" too. The app shows it right after the delete (#3).
- The Buttons page opens with nothing selected and a hint in the editor area; click the selected
  button again, an empty spot of the picture or press Esc to deselect. Switching between Front, Back
  and Top keeps the selection only if that button is visible in the view (#4).
- Removed the "Controller mode" row from the Profiles page: vendor command `05 01` reports the
  transport switch (2.4 GHz/USB or Bluetooth), not the output mode (X-input/D-input/Switch). It still
  selects the profile bank. The daemon also finds a controller whose dongle is `2dc8:6012` (D-input) by
  the vendor interface's report descriptor (untested on hardware); Switch mode is documented as
  unsupported (#5).

## [0.1.0] - 2026-12-22

First release, early. Tested on a real Ultimate 2 Wireless through its 2.4 GHz dongle: battery in
UPower, reading and writing profiles, button mapping from the desktop app, switching the active
profile (also persistently), lighting and the vibration test. Not yet tried on the hardware:
calibration, reset, macro upload and the USB cable connection; Bluetooth is not managed by the daemon.

### Added

- Daemon `8bitdo4linux` (system service) for the 8BitDo Ultimate 2 Wireless: the controller's battery
  shows up in UPower and desktop battery widgets while it is connected through its 2.4 GHz dongle or the
  USB cable, through a virtual battery device that games do not see.
- Socket with JSON lines for tools and the desktop app; access for root, the user of the active local
  session and an optional group.
- Command line: `status`, `watch`, `refresh`, `profile list/get/set/delete/active`, `settings set`
  (JSON merge patch), `settings led`, `macro upload/read` and `rumble test`; every write is read back
  and reported as verified.
- Protocol layer for Ultimate 2 profiles, settings and macros (all three slots), tested byte for byte
  against captures of the vendor's Windows software.
- Command line and socket: `profile activate <0|1|2|none> [--persist]` switches the active profile
  (or none) from the PC, `calibrate start|save|abort|run` calibrates sticks and triggers, and `reset`
  returns profiles, macros, motion and lighting to the state of a new controller without the
  firmware's factory commands.
- Desktop app `8bitdo4linux-app` (GTK4/libadwaita): connected controllers with connection, battery and
  firmware; pages for profiles, button mapping on a controller illustration (front, back and top
  views, the active profile's LED lit), sticks and triggers, vibration with a test, lighting, motion
  control and macros (import of the vendor app's `.ini` files); never-written profiles are edited
  from the factory defaults; Apply/Revert editing; guided calibration; reset to defaults; a header
  menu switches the controller's active profile, or no profile, from any page.
- CI (format, lint, tests) and a release workflow building a tarball, `.deb`, `.rpm` and an Arch package
  for x86_64 and aarch64.

### Fixed

- The controller no longer powers off when it is queried while no program reads its input: the daemon
  keeps the controller's input devices open, because the dongle otherwise stalls on its reply.
- `status --direct` holds the controller's input devices open first, or refuses.
