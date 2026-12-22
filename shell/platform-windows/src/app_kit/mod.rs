//! Thin Win32 adapters for `mako-ui` widgets: clipboard, virtual-key translation, system
//! reduced-motion query, and asynchronous desktop wallpaper luminance probing.

pub(crate) mod clipboard;
pub(crate) mod damage;
pub(crate) mod file_dialog;
pub(crate) mod image;
pub(crate) mod input;
pub(crate) mod wallpaper;
