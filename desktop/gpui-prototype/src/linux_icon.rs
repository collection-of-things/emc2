//! Sets the X11 window icon. Wayland compositors find it from the `emc2` app id.

use image::{ImageFormat, ImageResult, imageops::FilterType};
use x11rb::{
    connection::Connection,
    protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, PropMode, Window},
    wrapper::ConnectionExt as _,
};

const ICON: &[u8] = include_bytes!("../../../build/icon.png");
const SIZES: [u32; 5] = [16, 32, 48, 64, 128];

/// Call after the window opens. GPUI 0.2.2 exposes no X11 window handle,
/// so the window is found by the `_NET_WM_PID` GPUI sets on it.
pub fn set() {
    std::thread::spawn(|| {
        if let Err(error) = set_x11() {
            eprintln!("Could not set the window icon: {error}");
        }
    });
}

fn set_x11() -> Result<(), Box<dyn std::error::Error>> {
    let Ok((connection, screen)) = x11rb::connect(None) else {
        return Ok(());
    };
    let root = connection.setup().roots[screen].root;
    let pid = connection.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
    let Some(window) = find_window(&connection, root, pid, std::process::id()) else {
        return Ok(());
    };
    let icon = connection
        .intern_atom(false, b"_NET_WM_ICON")?
        .reply()?
        .atom;
    let data = icon_data(ICON, &SIZES)?;
    connection
        .change_property32(PropMode::REPLACE, window, icon, AtomEnum::CARDINAL, &data)?
        .check()?;
    Ok(())
}

/// Searches the window tree below `parent`, through any depth of window
/// manager frames, without descending into other processes' windows.
/// Windows that close during the search are skipped.
fn find_window(
    connection: &impl Connection,
    parent: Window,
    pid_atom: Atom,
    pid: u32,
) -> Option<Window> {
    let tree = connection.query_tree(parent).ok()?.reply().ok()?;
    tree.children.into_iter().find_map(|child| {
        let owner = connection
            .get_property(false, child, pid_atom, AtomEnum::CARDINAL, 0, 1)
            .ok()?
            .reply()
            .ok()
            .and_then(|reply| reply.value32()?.next());
        match owner {
            Some(owner) if owner == pid => Some(child),
            Some(_) => None,
            None => find_window(connection, child, pid_atom, pid),
        }
    })
}

/// Encodes `_NET_WM_ICON` data: width, height, then ARGB pixels for each size.
fn icon_data(png: &[u8], sizes: &[u32]) -> ImageResult<Vec<u32>> {
    let source = image::load_from_memory_with_format(png, ImageFormat::Png)?.into_rgba8();
    let mut data = Vec::new();
    for &size in sizes {
        let icon = image::imageops::resize(&source, size, size, FilterType::Triangle);
        data.extend([size, size]);
        data.extend(icon.pixels().map(|pixel| {
            let [red, green, blue, alpha] = pixel.0;
            u32::from_be_bytes([alpha, red, green, blue])
        }));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use std::io::Cursor;

    #[test]
    fn icon_data_lists_each_size_as_argb() {
        let mut png = Vec::new();
        RgbaImage::from_pixel(4, 4, Rgba([0x12, 0x34, 0x56, 0x78]))
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let data = icon_data(&png, &[1, 2]).unwrap();
        assert_eq!(data.len(), 2 + 1 + 2 + 4);
        assert_eq!(&data[..2], &[1, 1]);
        assert_eq!(&data[3..5], &[2, 2]);
        assert!(
            data.iter()
                .enumerate()
                .filter(|(index, _)| ![0, 1, 3, 4].contains(index))
                .all(|(_, pixel)| *pixel == 0x7812_3456)
        );
    }

    #[test]
    fn bundled_icon_fits_one_x11_request() {
        let data = icon_data(ICON, &SIZES).unwrap();
        let expected: u32 = SIZES.iter().map(|size| 2 + size * size).sum();
        assert_eq!(data.len(), expected as usize);
        assert!(data.len() * 4 < 262_140);
    }
}
