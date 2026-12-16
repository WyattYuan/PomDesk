use crate::geometry::Screen;
use std::collections::HashMap;
use std::mem::{size_of, size_of_val};
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Devices::{DeviceAndDriverInstallation::*, Properties::*},
        Graphics::Gdi::*,
        System::Registry::*,
        UI::WindowsAndMessaging::EDD_GET_DEVICE_INTERFACE_NAME,
    },
};

fn text(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&v| v == 0).unwrap_or(buf.len())])
}

// A GDI adapter number is useful for drawing while Windows reconfigures
// displays, but is never a persistent monitor identity.
pub(crate) fn monitor_id(adapter: &[u16]) -> String {
    let Some(end) = adapter.iter().position(|&v| v == 0) else {
        return String::new();
    };
    if end == 0 {
        return String::new();
    }
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as _,
            ..Default::default()
        };
        if !unsafe {
            EnumDisplayDevicesW(
                PCWSTR(adapter.as_ptr()),
                index,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        }
        .as_bool()
        {
            break;
        }
        if device.StateFlags.contains(DISPLAY_DEVICE_ACTIVE) && device.DeviceID[0] != 0 {
            return text(&device.DeviceID);
        }
    }
    text(adapter)
}

// A virtual display can create a new Windows device instance on each
// connection. Fall back to its interface path if the serial isn't unique.
pub(crate) fn stabilize(screens: &mut [Screen]) {
    let ids = aliases(screens.iter().map(|screen| screen.name.as_str()));
    for screen in screens {
        if let Some(id) = ids.get(&screen.name) {
            screen.name.clone_from(id);
        }
    }
}

pub(super) fn aliases<'a>(names: impl Iterator<Item = &'a str>) -> HashMap<String, String> {
    let mut ids = HashMap::new();
    for name in names {
        if name.starts_with(r"\\?\") && !ids.contains_key(name) {
            ids.insert(name.to_owned(), read_identity(name));
        }
    }
    let mut counts = HashMap::new();
    for id in ids.values().flatten() {
        *counts.entry(id.clone()).or_insert(0) += 1;
    }
    ids.into_iter()
        .filter_map(|(name, id)| {
            let id = id?;
            (counts[&id] == 1).then_some((name, id))
        })
        .collect()
}

fn read_identity(path: &str) -> Option<String> {
    let path: Vec<_> = path.encode_utf16().chain([0]).collect();
    let mut instance = [0u16; MAX_DEVICE_ID_LEN as usize];
    let mut bytes = size_of_val(&instance) as u32;
    let mut kind = DEVPROPTYPE::default();
    let mut node = 0;
    let mut key = HKEY::default();
    unsafe {
        if CM_Get_Device_Interface_PropertyW(
            PCWSTR(path.as_ptr()),
            &DEVPKEY_Device_InstanceId,
            &mut kind,
            Some(instance.as_mut_ptr().cast()),
            &mut bytes,
            0,
        ) != CR_SUCCESS
            || kind != DEVPROP_TYPE_STRING
            || instance[0] == 0
            || !instance.contains(&0)
            || CM_Locate_DevNodeW(
                &mut node,
                PCWSTR(instance.as_ptr()),
                CM_LOCATE_DEVNODE_PHANTOM,
            ) != CR_SUCCESS
            || CM_Open_DevNode_Key(
                node,
                KEY_QUERY_VALUE.0,
                0,
                RegDisposition_OpenExisting,
                &mut key,
                CM_REGISTRY_HARDWARE,
            ) != CR_SUCCESS
        {
            return None;
        }
        let mut edid = [0u8; 4096];
        let mut size = edid.len() as u32;
        let result = RegGetValueW(
            key,
            PCWSTR::null(),
            w!("EDID"),
            RRF_RT_REG_BINARY,
            None,
            Some(edid.as_mut_ptr().cast()),
            Some(&mut size),
        );
        let _ = RegCloseKey(key);
        result.ok().ok()?;
        serial(&edid[..size as usize])
    }
}

fn serial(edid: &[u8]) -> Option<String> {
    let block = edid.get(..128)?;
    if block[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || block.iter().copied().fold(0u8, u8::wrapping_add) != 0
    {
        return None;
    }
    let number = &block[12..16];
    let serial = if number == [0; 4] || number == [255; 4] {
        let desc = block[54..126]
            .as_chunks::<18>()
            .0
            .iter()
            .find(|d| d[..5] == [0, 0, 0, 255, 0])?;
        let text = std::str::from_utf8(&desc[5..]).ok()?.trim();
        if !text.bytes().any(|b| b.is_ascii_alphanumeric() && b != b'0') {
            return None;
        }
        text.as_bytes()
    } else {
        number
    };
    // Hash the manufacturer/product and serial, excluding timing blocks.
    let id = block[8..12]
        .iter()
        .chain(serial)
        .fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        });
    Some(format!("edid-{id:016x}"))
}

#[cfg(test)]
mod tests {
    use super::serial;

    #[test]
    fn monitor_identity_ignores_mode_changes_but_not_serial_changes() {
        let mut data = [0u8; 128];
        data[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        let checksum = |data: &mut [u8; 128]| {
            data[127] = data[..127].iter().copied().fold(0u8, u8::wrapping_sub);
        };
        checksum(&mut data);
        assert_eq!(serial(&data), None);
        data[12] = 7;
        checksum(&mut data);
        let id = serial(&data).unwrap();
        data[57] = 1;
        assert_eq!(serial(&data), None);
        checksum(&mut data);
        assert_eq!(serial(&data).unwrap(), id);
        data[12] = 8;
        checksum(&mut data);
        assert_ne!(serial(&data).unwrap(), id);
        data[12] = 0;
        data[57] = 255;
        data[59..72].copy_from_slice(b"SN1234567890\n");
        checksum(&mut data);
        assert!(serial(&data).is_some());
    }
}
