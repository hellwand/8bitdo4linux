//! Desktop app for the 8bitdo4linux daemon. `client`, `commands` and `model` are GTK-free and
//! unit-testable; `art` draws the controller, `ui`/`device`/`pages` build the windows.

pub mod art;
pub mod backup;
pub mod calibrate;
pub mod client;
pub mod commands;
pub mod device;
pub mod extra_lights;
pub mod fields;
pub mod firmware;
pub mod firmware_update;
pub mod leds;
pub mod library;
pub mod live;
pub mod macro_editor;
pub mod macro_library;
pub mod macro_steps;
pub mod menu;
pub mod model;
pub mod pages;
pub mod ring_lights;
mod status;
pub mod switch_off;
pub mod ui;
pub mod versions;
pub mod vibration_test;
pub mod wheel;
