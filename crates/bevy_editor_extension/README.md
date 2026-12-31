# Bevy Editor Extension

[![License](https://img.shields.io/badge/license-MIT%2FApache-blue.svg)](https://github.com/bevyengine/bevy#license)
[![Crates.io](https://img.shields.io/crates/v/bevy_editor_extension.svg)](https://crates.io/crates/bevy_editor_extension)
[![Downloads](https://img.shields.io/crates/d/bevy_editor_extension.svg)](https://crates.io/crates/bevy_editor_extension)
[![Docs](https://docs.rs/bevy_editor_extension/badge.svg)](https://docs.rs/bevy_editor_extension/latest/bevy_editor_extension/)
[![Discord](https://img.shields.io/discord/691052431525675048.svg?label=&logo=discord&logoColor=ffffff&color=7389D8&labelColor=6A7EC2)](https://discord.gg/bevy)

Loads extensions of the editor: libraries with a Bevy `Plugin` that are compiled apart from the editor and loaded when it starts. The package of an extension says which build of Bevy its library fits, and that is checked before the library is opened.
