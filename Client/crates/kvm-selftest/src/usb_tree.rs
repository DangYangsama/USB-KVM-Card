//! Windows SetupAPI / CfgMgr32 / USB Hub IOCTL topology and negotiated link speed inspection.
//!
//! Verifies HW Rev 2 dual-`CH334F` USB topology:
//! - Master Hub (`ParentHub_Master`) owns `413D:2107` and `MS2109-Pro` (USB 2.0 High-Speed 480 Mbps)
//! - Slave Hub (`ParentHub_Slave`) owns `413D:2108` (`bcdDevice` tracks controlled topology)
//! - `ParentHub_Master != ParentHub_Slave`
//! - Resolves any Windows drive letter (`E:\`) to its physical USB disk, parent Hub, and link speed.

use serde::Serialize;

/// USB negotiated link speed reported by `USB_NODE_CONNECTION_INFORMATION_EX.Speed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum UsbSpeed {
    LowSpeed,
    FullSpeed,
    HighSpeed,
    SuperSpeed,
    Unknown(u8),
}

impl UsbSpeed {
    pub const fn from_win_byte(byte: u8) -> Self {
        match byte {
            0 => Self::LowSpeed,
            1 => Self::FullSpeed,
            2 => Self::HighSpeed,
            3 => Self::SuperSpeed,
            other => Self::Unknown(other),
        }
    }

    pub const fn is_high_speed_or_faster(self) -> bool {
        matches!(self, Self::HighSpeed | Self::SuperSpeed)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::LowSpeed => "Low-Speed (1.5 Mbps)",
            Self::FullSpeed => "Full-Speed (12 Mbps)",
            Self::HighSpeed => "High-Speed (480 Mbps)",
            Self::SuperSpeed => "SuperSpeed (5+ Gbps)",
            Self::Unknown(_) => "Unknown",
        }
    }
}

/// Parsed USB VID/PID/REV extracted from a Windows PnP Device Instance ID or Hardware ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbIds {
    pub vid: u16,
    pub pid: u16,
    pub rev: Option<u16>,
}

/// Extracts `VID_xxxx`, `PID_xxxx`, and optional `REV_xxxx` (`bcdDevice`) from a Windows PnP ID.
pub fn parse_usb_ids(text: &str) -> Option<UsbIds> {
    let upper = text.to_ascii_uppercase();
    let vid = extract_hex_u16(&upper, "VID_")?;
    let pid = extract_hex_u16(&upper, "PID_")?;
    let rev = extract_hex_u16(&upper, "REV_");
    Some(UsbIds { vid, pid, rev })
}

fn extract_hex_u16(haystack: &str, prefix: &str) -> Option<u16> {
    let start = haystack.find(prefix)? + prefix.len();
    let slice = haystack.get(start..start + 4)?;
    u16::from_str_radix(slice, 16).ok()
}

/// Result of Stage 1 USB topology scan (`T01`).
#[derive(Debug, Clone, Serialize)]
pub struct BoardTopology {
    pub master_hub: String,
    pub slave_hub: String,
    pub controller_instance_id: String,
    pub controlled_instance_id: String,
    pub controlled_bcd_device: Option<u16>,
    pub ms2109_name: String,
    pub ms2109_instance_id: String,
    pub ms2109_speed: UsbSpeed,
}

/// Parent Hub and link speed resolved for a Windows logical drive letter (e.g. `E:`).
#[derive(Debug, Clone, Serialize)]
pub struct DriveUsbLocation {
    pub drive_letter: char,
    pub physical_drive_number: u32,
    pub usb_instance_id: String,
    pub parent_hub: String,
    pub speed: UsbSpeed,
}

/// Packed USB device descriptor (18 bytes) matching WDK `USB_DEVICE_DESCRIPTOR`.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct UsbDeviceDescriptor {
    pub b_length: u8,
    pub b_descriptor_type: u8,
    pub bcd_usb: u16,
    pub b_device_class: u8,
    pub b_device_sub_class: u8,
    pub b_device_protocol: u8,
    pub b_max_packet_size0: u8,
    pub id_vendor: u16,
    pub id_product: u16,
    pub bcd_device: u16,
    pub i_manufacturer: u8,
    pub i_product: u8,
    pub i_serial_number: u8,
    pub b_num_configurations: u8,
}

/// Fixed 35-byte header of WDK `USB_NODE_CONNECTION_INFORMATION_EX` (`#include <pshpack1.h>`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct UsbNodeConnectionInfoExHeader {
    pub connection_index: u32,
    pub device_descriptor: UsbDeviceDescriptor,
    pub current_configuration_value: u8,
    pub speed: u8,
    pub device_is_hub: u8,
    pub device_address: u16,
    pub number_of_open_pipes: u32,
    pub connection_status: u32,
}

/// Fixed WDK `USB_NODE_INFORMATION` layout (`IOCTL_USB_GET_NODE_INFORMATION`).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct UsbNodeInformation {
    pub node_type: u32,
    // USB_HUB_INFORMATION begins at offset 4:
    //   USB_HUB_DESCRIPTOR: bDescriptorLength(1), bDescriptorType(1), bNumberOfPorts(1), ...
    pub b_descriptor_length: u8,
    pub b_descriptor_type: u8,
    pub b_number_of_ports: u8,
    pub _rest: [u8; 69],
}

#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use std::ffi::{OsStr, OsString};
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::ptr;

    use kvm_core::protocol::{CONTROLLED_PRODUCT_ID, CONTROLLER_PRODUCT_ID, VENDOR_ID};
    use windows_sys::core::GUID;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_Device_IDW, CM_Get_Parent, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
        SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW,
        SetupDiGetDeviceInterfaceDetailW, SetupDiGetDeviceRegistryPropertyW, CR_SUCCESS,
        DIGCF_ALLCLASSES, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, HDEVINFO, SPDRP_ADDRESS,
        SPDRP_DEVICEDESC, SPDRP_FRIENDLYNAME, SPDRP_HARDWAREID, SP_DEVICE_INTERFACE_DATA,
        SP_DEVICE_INTERFACE_DETAIL_DATA_W, SP_DEVINFO_DATA,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    use super::{
        parse_usb_ids, BoardTopology, DriveUsbLocation, UsbIds, UsbNodeConnectionInfoExHeader,
        UsbNodeInformation, UsbSpeed,
    };

    const IOCTL_USB_GET_NODE_INFORMATION: u32 = 0x0022_0408;
    const IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX: u32 = 0x0022_0448;
    const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
    const DEVICE_CONNECTED: u32 = 1;

    /// `{f18a0e88-c30c-11d0-8815-00a0c906bed8}` (`GUID_DEVINTERFACE_USB_HUB`)
    const GUID_DEVINTERFACE_USB_HUB: GUID = GUID {
        data1: 0xf18a_0e88,
        data2: 0xc30c,
        data3: 0x11d0,
        data4: [0x88, 0x15, 0x00, 0xa0, 0xc9, 0x06, 0xbe, 0xd8],
    };

    /// `{53f56307-b6bf-11d0-94f2-00a0c91efb8b}` (`GUID_DEVINTERFACE_DISK`)
    const GUID_DEVINTERFACE_DISK: GUID = GUID {
        data1: 0x53f5_6307,
        data2: 0xb6bf,
        data3: 0x11d0,
        data4: [0x94, 0xf2, 0x00, 0xa0, 0xc9, 0x1e, 0xfb, 0x8b],
    };

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct StorageDeviceNumber {
        device_type: u32,
        device_number: u32,
        partition_number: u32,
    }

    const fn is_valid_devinfo(hdev: HDEVINFO) -> bool {
        hdev != -1 && hdev != 0
    }

    struct DevInfoSet(HDEVINFO);

    impl Drop for DevInfoSet {
        fn drop(&mut self) {
            if is_valid_devinfo(self.0) {
                // SAFETY: `self.0` was created by `SetupDiGetClassDevsW`.
                unsafe { SetupDiDestroyDeviceInfoList(self.0) };
            }
        }
    }

    struct SafeHandle(HANDLE);

    impl Drop for SafeHandle {
        fn drop(&mut self) {
            if self.0 != INVALID_HANDLE_VALUE && !self.0.is_null() {
                // SAFETY: `self.0` was opened via `CreateFileW`.
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    #[derive(Debug, Clone)]
    struct PnpDevice {
        dev_inst: u32,
        instance_id: String,
        friendly_name: String,
        description: String,
        hardware_ids: Vec<String>,
        port_address: Option<u32>,
    }

    impl PnpDevice {
        fn display_name(&self) -> &str {
            if !self.friendly_name.is_empty() {
                &self.friendly_name
            } else if !self.description.is_empty() {
                &self.description
            } else {
                &self.instance_id
            }
        }

        fn usb_ids(&self) -> Option<UsbIds> {
            for hwid in &self.hardware_ids {
                if let Some(ids) = parse_usb_ids(hwid) {
                    if ids.rev.is_some() {
                        return Some(ids);
                    }
                }
            }
            parse_usb_ids(&self.instance_id).or_else(|| {
                self.hardware_ids
                    .iter()
                    .find_map(|hwid| parse_usb_ids(hwid))
            })
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn from_wide_nul(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        OsString::from_wide(&buf[..len])
            .to_string_lossy()
            .into_owned()
    }

    fn from_multi_sz(buf: &[u16]) -> Vec<String> {
        let mut out = Vec::new();
        let mut start = 0usize;
        while start < buf.len() {
            if buf[start] == 0 {
                break;
            }
            let end = buf[start..]
                .iter()
                .position(|&c| c == 0)
                .map(|off| start + off)
                .unwrap_or(buf.len());
            out.push(
                OsString::from_wide(&buf[start..end])
                    .to_string_lossy()
                    .into_owned(),
            );
            start = end + 1;
        }
        out
    }

    fn get_device_instance_id(hdev: HDEVINFO, dev_info: &mut SP_DEVINFO_DATA) -> Option<String> {
        let mut buf = [0u16; 512];
        let mut required = 0u32;
        // SAFETY: valid HDEVINFO, SP_DEVINFO_DATA, and output buffer.
        let ok = unsafe {
            SetupDiGetDeviceInstanceIdW(
                hdev,
                dev_info,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut required,
            )
        };
        if ok != 0 {
            Some(from_wide_nul(&buf))
        } else {
            None
        }
    }

    fn get_reg_string_prop(hdev: HDEVINFO, dev_info: &mut SP_DEVINFO_DATA, prop: u32) -> String {
        let mut buf = [0u16; 512];
        let mut reg_type = 0u32;
        let mut required = 0u32;
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                hdev,
                dev_info,
                prop,
                &mut reg_type,
                buf.as_mut_ptr().cast::<u8>(),
                (buf.len() * 2) as u32,
                &mut required,
            )
        };
        if ok != 0 {
            from_wide_nul(&buf)
        } else {
            String::new()
        }
    }

    fn get_reg_multi_sz_prop(
        hdev: HDEVINFO,
        dev_info: &mut SP_DEVINFO_DATA,
        prop: u32,
    ) -> Vec<String> {
        let mut buf = [0u16; 2048];
        let mut reg_type = 0u32;
        let mut required = 0u32;
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                hdev,
                dev_info,
                prop,
                &mut reg_type,
                buf.as_mut_ptr().cast::<u8>(),
                (buf.len() * 2) as u32,
                &mut required,
            )
        };
        if ok != 0 {
            from_multi_sz(&buf)
        } else {
            Vec::new()
        }
    }

    fn get_reg_u32_prop(hdev: HDEVINFO, dev_info: &mut SP_DEVINFO_DATA, prop: u32) -> Option<u32> {
        let mut val = 0u32;
        let mut reg_type = 0u32;
        let mut required = 0u32;
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                hdev,
                dev_info,
                prop,
                &mut reg_type,
                (&mut val as *mut u32).cast::<u8>(),
                size_of::<u32>() as u32,
                &mut required,
            )
        };
        if ok != 0 {
            Some(val)
        } else {
            None
        }
    }

    fn cm_device_id(dev_inst: u32) -> Option<String> {
        let mut buf = [0u16; 512];
        // SAFETY: `buf` is 512 UTF-16 code units.
        let cr = unsafe { CM_Get_Device_IDW(dev_inst, buf.as_mut_ptr(), buf.len() as u32, 0) };
        if cr == CR_SUCCESS {
            Some(from_wide_nul(&buf))
        } else {
            None
        }
    }

    fn cm_parent(dev_inst: u32) -> Option<u32> {
        let mut parent = 0u32;
        let cr = unsafe { CM_Get_Parent(&mut parent, dev_inst, 0) };
        if cr == CR_SUCCESS {
            Some(parent)
        } else {
            None
        }
    }

    /// Maps uppercase Hub Device Instance ID -> Hub symbolic device interface path (`\\?\usb#...`).
    fn enumerate_usb_hubs() -> HashMap<String, String> {
        let mut map = HashMap::new();
        let hdev = unsafe {
            SetupDiGetClassDevsW(
                &GUID_DEVINTERFACE_USB_HUB,
                ptr::null(),
                ptr::null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };
        if !is_valid_devinfo(hdev) {
            return map;
        }
        let _guard = DevInfoSet(hdev);

        let mut idx = 0u32;
        loop {
            let mut iface_data: SP_DEVICE_INTERFACE_DATA = unsafe { zeroed() };
            iface_data.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            let ok = unsafe {
                SetupDiEnumDeviceInterfaces(
                    hdev,
                    ptr::null(),
                    &GUID_DEVINTERFACE_USB_HUB,
                    idx,
                    &mut iface_data,
                )
            };
            if ok == 0 {
                break;
            }
            idx += 1;

            let mut required_bytes = 0u32;
            unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    hdev,
                    &iface_data,
                    ptr::null_mut(),
                    0,
                    &mut required_bytes,
                    ptr::null_mut(),
                );
            }
            if required_bytes == 0 || required_bytes > 16_384 {
                continue;
            }

            let mut raw = vec![0u8; required_bytes as usize];
            let detail_ptr = raw.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            // SAFETY: `raw` is large enough for `SP_DEVICE_INTERFACE_DETAIL_DATA_W` + path.
            unsafe {
                (*detail_ptr).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            }
            let mut dev_info: SP_DEVINFO_DATA = unsafe { zeroed() };
            dev_info.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;

            let ok = unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    hdev,
                    &iface_data,
                    detail_ptr,
                    required_bytes,
                    ptr::null_mut(),
                    &mut dev_info,
                )
            };
            if ok == 0 {
                continue;
            }

            let path_offset = std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
            let wide_slice = unsafe {
                std::slice::from_raw_parts(
                    raw.as_ptr().add(path_offset).cast::<u16>(),
                    (required_bytes as usize - path_offset) / 2,
                )
            };
            let hub_path = from_wide_nul(wide_slice);
            if let Some(inst_id) = get_device_instance_id(hdev, &mut dev_info) {
                map.insert(inst_id.to_ascii_uppercase(), hub_path);
            }
        }
        map
    }

    fn enumerate_present_devices() -> Vec<PnpDevice> {
        let mut devices = Vec::new();
        let hdev = unsafe {
            SetupDiGetClassDevsW(
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                DIGCF_ALLCLASSES | DIGCF_PRESENT,
            )
        };
        if !is_valid_devinfo(hdev) {
            return devices;
        }
        let _guard = DevInfoSet(hdev);

        let mut idx = 0u32;
        loop {
            let mut dev_info: SP_DEVINFO_DATA = unsafe { zeroed() };
            dev_info.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            if unsafe { SetupDiEnumDeviceInfo(hdev, idx, &mut dev_info) } == 0 {
                break;
            }
            idx += 1;

            let Some(instance_id) = get_device_instance_id(hdev, &mut dev_info) else {
                continue;
            };
            let friendly_name = get_reg_string_prop(hdev, &mut dev_info, SPDRP_FRIENDLYNAME);
            let description = get_reg_string_prop(hdev, &mut dev_info, SPDRP_DEVICEDESC);
            let hardware_ids = get_reg_multi_sz_prop(hdev, &mut dev_info, SPDRP_HARDWAREID);
            let port_address = get_reg_u32_prop(hdev, &mut dev_info, SPDRP_ADDRESS);

            devices.push(PnpDevice {
                dev_inst: dev_info.DevInst,
                instance_id,
                friendly_name,
                description,
                hardware_ids,
                port_address,
            });
        }
        devices
    }

    struct HubAncestor {
        hub_id: String,
        hub_path: String,
        usb_child_dev_inst: u32,
        usb_child_id: String,
    }

    /// Walks `CM_Get_Parent` upwards from `dev_inst` until reaching a present USB Hub.
    fn find_usb_hub_ancestor(dev_inst: u32, hubs: &HashMap<String, String>) -> Option<HubAncestor> {
        let mut child_inst = dev_inst;
        let mut child_id = cm_device_id(dev_inst).unwrap_or_default();
        for _ in 0..16 {
            let parent = cm_parent(child_inst)?;
            let parent_id = cm_device_id(parent)?;
            let key = parent_id.to_ascii_uppercase();
            if let Some(hub_path) = hubs.get(&key) {
                return Some(HubAncestor {
                    hub_id: parent_id,
                    hub_path: hub_path.clone(),
                    usb_child_dev_inst: child_inst,
                    usb_child_id: child_id,
                });
            }
            child_inst = parent;
            child_id = parent_id;
        }
        None
    }

    /// Queries a USB Hub port via `IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX`.
    fn query_hub_port(hub_path: &str, port: u32) -> Option<UsbNodeConnectionInfoExHeader> {
        let wide = to_wide(hub_path);
        let raw_handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if raw_handle == INVALID_HANDLE_VALUE || raw_handle.is_null() {
            return None;
        }
        let _handle = SafeHandle(raw_handle);

        let mut buf = vec![0u8; 1024];
        buf[0..4].copy_from_slice(&port.to_le_bytes());
        let mut bytes_returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                raw_handle,
                IOCTL_USB_GET_NODE_CONNECTION_INFORMATION_EX,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                &mut bytes_returned,
                ptr::null_mut(),
            )
        };
        if ok == 0 || (bytes_returned as usize) < size_of::<UsbNodeConnectionInfoExHeader>() {
            return None;
        }
        let header =
            unsafe { ptr::read_unaligned(buf.as_ptr().cast::<UsbNodeConnectionInfoExHeader>()) };
        if header.connection_status == DEVICE_CONNECTED {
            Some(header)
        } else {
            None
        }
    }

    fn query_hub_num_ports(hub_path: &str) -> u32 {
        let wide = to_wide(hub_path);
        let raw_handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_WRITE,
                FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        if raw_handle == INVALID_HANDLE_VALUE || raw_handle.is_null() {
            return 16;
        }
        let _handle = SafeHandle(raw_handle);

        let mut info: UsbNodeInformation = unsafe { zeroed() };
        let mut bytes_returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                raw_handle,
                IOCTL_USB_GET_NODE_INFORMATION,
                (&mut info as *mut UsbNodeInformation).cast(),
                size_of::<UsbNodeInformation>() as u32,
                (&mut info as *mut UsbNodeInformation).cast(),
                size_of::<UsbNodeInformation>() as u32,
                &mut bytes_returned,
                ptr::null_mut(),
            )
        };
        if ok != 0 && info.b_number_of_ports > 0 {
            u32::from(info.b_number_of_ports)
        } else {
            16
        }
    }

    /// Reads the real negotiated speed & USB device descriptor for a USB device attached to `hub`.
    fn query_child_connection(
        ancestor: &HubAncestor,
        devices: &[PnpDevice],
        expected_ids: Option<UsbIds>,
    ) -> Option<UsbNodeConnectionInfoExHeader> {
        // First try the PnP port address (`SPDRP_ADDRESS`) of the direct child under the hub.
        if let Some(child_dev) = devices
            .iter()
            .find(|d| d.dev_inst == ancestor.usb_child_dev_inst)
        {
            if let Some(port) = child_dev.port_address.filter(|&p| p > 0) {
                if let Some(info) = query_hub_port(&ancestor.hub_path, port) {
                    if let Some(ids) = expected_ids {
                        if info.device_descriptor.id_vendor == ids.vid
                            && info.device_descriptor.id_product == ids.pid
                        {
                            return Some(info);
                        }
                    } else {
                        return Some(info);
                    }
                }
            }
        }

        // Fallback: scan every port of the hub and match by VID/PID.
        let ids = expected_ids.or_else(|| parse_usb_ids(&ancestor.usb_child_id))?;
        let ports = query_hub_num_ports(&ancestor.hub_path);
        for port in 1..=ports {
            if let Some(info) = query_hub_port(&ancestor.hub_path, port) {
                if info.device_descriptor.id_vendor == ids.vid
                    && info.device_descriptor.id_product == ids.pid
                {
                    return Some(info);
                }
            }
        }
        None
    }

    fn find_root_usb_device(devices: &[PnpDevice], vid: u16, pid: u16) -> Option<&PnpDevice> {
        // Prefer the top-level `USB\VID_...` node (not `&MI_xx` child interfaces).
        devices
            .iter()
            .find(|d| {
                let upper = d.instance_id.to_ascii_uppercase();
                upper.starts_with("USB\\")
                    && !upper.contains("&MI_")
                    && d.usb_ids()
                        .is_some_and(|ids| ids.vid == vid && ids.pid == pid)
            })
            .or_else(|| {
                devices.iter().find(|d| {
                    d.usb_ids()
                        .is_some_and(|ids| ids.vid == vid && ids.pid == pid)
                })
            })
    }

    /// Runs Stage 1 (`T01`) USB topology scan & assertions.
    pub fn scan_board_topology() -> Result<BoardTopology, String> {
        let hubs = enumerate_usb_hubs();
        let devices = enumerate_present_devices();

        // 1. Master controller: VID_413D&PID_2107
        let controller = find_root_usb_device(&devices, VENDOR_ID, CONTROLLER_PRODUCT_ID)
            .ok_or_else(|| {
                "Master USB controller 413D:2107 not found in Windows USB device tree".to_string()
            })?;
        let master_anc = find_usb_hub_ancestor(controller.dev_inst, &hubs).ok_or_else(|| {
            format!(
                "Cannot resolve ParentHub_Master for controller {}",
                controller.instance_id
            )
        })?;

        // 2. Slave controlled composite HID: VID_413D&PID_2108
        let controlled = find_root_usb_device(&devices, VENDOR_ID, CONTROLLED_PRODUCT_ID)
            .ok_or_else(|| {
                "Slave controlled HID 413D:2108 not found in Windows USB device tree".to_string()
            })?;
        let slave_anc = find_usb_hub_ancestor(controlled.dev_inst, &hubs).ok_or_else(|| {
            format!(
                "Cannot resolve ParentHub_Slave for controlled device {}",
                controlled.instance_id
            )
        })?;

        if master_anc.hub_id.eq_ignore_ascii_case(&slave_anc.hub_id) {
            return Err(format!(
                "ParentHub_Master == ParentHub_Slave ({}): expected two distinct CH334F hubs",
                master_anc.hub_id
            ));
        }

        let controlled_conn = query_child_connection(
            &slave_anc,
            &devices,
            Some(UsbIds {
                vid: VENDOR_ID,
                pid: CONTROLLED_PRODUCT_ID,
                rev: None,
            }),
        );
        let controlled_bcd_device = controlled_conn
            .map(|c| c.device_descriptor.bcd_device)
            .or_else(|| controlled.usb_ids().and_then(|ids| ids.rev));

        // 3. MS2109-Pro UVC capture device on ParentHub_Master at High-Speed (480 Mbps)
        let ms2109_pro = devices.iter().find(|d| {
            let name_ok = d.display_name().to_ascii_lowercase().contains("ms2109-pro");
            if !name_ok {
                return false;
            }
            find_usb_hub_ancestor(d.dev_inst, &hubs)
                .is_some_and(|anc| anc.hub_id.eq_ignore_ascii_case(&master_anc.hub_id))
        });

        let ms2109_dev = match ms2109_pro {
            Some(dev) => dev,
            None => {
                // Distinguish "EEPROM not loaded (generic MS2109)" vs "MS2109 completely missing".
                let generic_on_master = devices.iter().find(|d| {
                    let upper_id = d.instance_id.to_ascii_uppercase();
                    let lower_name = d.display_name().to_ascii_lowercase();
                    let looks_like_ms2109 = upper_id.contains("VID_534D&PID_2109")
                        || lower_name.contains("ms2109")
                        || lower_name.contains("usb video")
                        || lower_name.contains("macrosilicon");
                    looks_like_ms2109
                        && find_usb_hub_ancestor(d.dev_inst, &hubs)
                            .is_some_and(|anc| anc.hub_id.eq_ignore_ascii_case(&master_anc.hub_id))
                });
                if let Some(generic) = generic_on_master {
                    return Err(format!(
                        "Found capture device {:?} ({}) on ParentHub_Master, but friendly name does not contain \"MS2109-Pro\" (EEPROM ms2109-pro.bin missing or not loaded)",
                        generic.display_name(),
                        generic.instance_id
                    ));
                }
                // Check if MS2109-Pro exists under a different hub.
                if let Some(wrong_hub) = devices
                    .iter()
                    .find(|d| d.display_name().to_ascii_lowercase().contains("ms2109-pro"))
                {
                    let other_hub = find_usb_hub_ancestor(wrong_hub.dev_inst, &hubs)
                        .map(|a| a.hub_id)
                        .unwrap_or_else(|| "<unknown>".to_string());
                    return Err(format!(
                        "MS2109-Pro found under hub {other_hub}, expected ParentHub_Master {}",
                        master_anc.hub_id
                    ));
                }
                return Err(format!(
                    "MS2109-Pro UVC device missing under ParentHub_Master ({})",
                    master_anc.hub_id
                ));
            }
        };

        let ms_anc = find_usb_hub_ancestor(ms2109_dev.dev_inst, &hubs).ok_or_else(|| {
            format!(
                "Cannot resolve ParentHub_Master for MS2109-Pro ({})",
                ms2109_dev.instance_id
            )
        })?;
        let ms_conn =
            query_child_connection(&ms_anc, &devices, parse_usb_ids(&ms_anc.usb_child_id))
                .ok_or_else(|| {
                    format!(
                        "Failed to query USB hub connection speed for MS2109-Pro on {}",
                        ms_anc.hub_id
                    )
                })?;
        let ms_speed = UsbSpeed::from_win_byte(ms_conn.speed);
        if !ms_speed.is_high_speed_or_faster() {
            return Err(format!(
                "MS2109-Pro negotiated {} instead of USB 2.0 High-Speed (480 Mbps)",
                ms_speed.label()
            ));
        }

        Ok(BoardTopology {
            master_hub: master_anc.hub_id,
            slave_hub: slave_anc.hub_id,
            controller_instance_id: controller.instance_id.clone(),
            controlled_instance_id: controlled.instance_id.clone(),
            controlled_bcd_device,
            ms2109_name: ms2109_dev.display_name().to_string(),
            ms2109_instance_id: ms_anc.usb_child_id,
            ms2109_speed: ms_speed,
        })
    }

    /// Queries the current `bcdDevice` of `413D:2108` (`0x0200` Dual / `0x0201` BootOnly / `0x0202` AbsOnly).
    pub fn query_controlled_bcd_device() -> Option<u16> {
        let hubs = enumerate_usb_hubs();
        let devices = enumerate_present_devices();
        let controlled = find_root_usb_device(&devices, VENDOR_ID, CONTROLLED_PRODUCT_ID)?;
        if let Some(anc) = find_usb_hub_ancestor(controlled.dev_inst, &hubs) {
            if let Some(conn) = query_child_connection(
                &anc,
                &devices,
                Some(UsbIds {
                    vid: VENDOR_ID,
                    pid: CONTROLLED_PRODUCT_ID,
                    rev: None,
                }),
            ) {
                return Some(conn.device_descriptor.bcd_device);
            }
        }
        controlled.usb_ids().and_then(|ids| ids.rev)
    }

    /// Checks whether `413D:2108` is currently present (and optionally attached to `expected_hub`).
    pub fn is_controlled_present(expected_hub: Option<&str>) -> bool {
        let hubs = enumerate_usb_hubs();
        let devices = enumerate_present_devices();
        let Some(controlled) = find_root_usb_device(&devices, VENDOR_ID, CONTROLLED_PRODUCT_ID)
        else {
            return false;
        };
        match expected_hub {
            Some(target) => find_usb_hub_ancestor(controlled.dev_inst, &hubs)
                .is_some_and(|anc| anc.hub_id.eq_ignore_ascii_case(target)),
            None => true,
        }
    }

    fn query_storage_device_number(path: &str) -> Option<u32> {
        let wide = to_wide(path);
        let raw_handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                ptr::null(),
                OPEN_EXISTING,
                0,
                ptr::null_mut(),
            )
        };
        // Retry with GENERIC_READ if 0 access fails on some drivers.
        let raw_handle = if raw_handle == INVALID_HANDLE_VALUE || raw_handle.is_null() {
            unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    ptr::null(),
                    OPEN_EXISTING,
                    0,
                    ptr::null_mut(),
                )
            }
        } else {
            raw_handle
        };
        if raw_handle == INVALID_HANDLE_VALUE || raw_handle.is_null() {
            return None;
        }
        let _handle = SafeHandle(raw_handle);

        let mut sdn = StorageDeviceNumber::default();
        let mut bytes_returned = 0u32;
        let ok = unsafe {
            DeviceIoControl(
                raw_handle,
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                ptr::null(),
                0,
                (&mut sdn as *mut StorageDeviceNumber).cast(),
                size_of::<StorageDeviceNumber>() as u32,
                &mut bytes_returned,
                ptr::null_mut(),
            )
        };
        if ok != 0 {
            Some(sdn.device_number)
        } else {
            None
        }
    }

    /// Resolves a Windows drive letter (e.g. `'E'`) to its physical disk number, parent USB Hub,
    /// and negotiated USB link speed.
    pub fn resolve_drive_usb_location(drive_letter: char) -> Result<DriveUsbLocation, String> {
        let upper = drive_letter.to_ascii_uppercase();
        let vol_path = format!(r"\\.\{upper}:");
        let target_disk_num = query_storage_device_number(&vol_path).ok_or_else(|| {
            format!("Cannot query IOCTL_STORAGE_GET_DEVICE_NUMBER for {vol_path}")
        })?;

        let hubs = enumerate_usb_hubs();
        let devices = enumerate_present_devices();

        let hdev = unsafe {
            SetupDiGetClassDevsW(
                &GUID_DEVINTERFACE_DISK,
                ptr::null(),
                ptr::null_mut(),
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
        };
        if !is_valid_devinfo(hdev) {
            return Err("SetupDiGetClassDevsW(GUID_DEVINTERFACE_DISK) failed".to_string());
        }
        let _guard = DevInfoSet(hdev);

        let mut idx = 0u32;
        loop {
            let mut iface_data: SP_DEVICE_INTERFACE_DATA = unsafe { zeroed() };
            iface_data.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
            let ok = unsafe {
                SetupDiEnumDeviceInterfaces(
                    hdev,
                    ptr::null(),
                    &GUID_DEVINTERFACE_DISK,
                    idx,
                    &mut iface_data,
                )
            };
            if ok == 0 {
                break;
            }
            idx += 1;

            let mut required_bytes = 0u32;
            unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    hdev,
                    &iface_data,
                    ptr::null_mut(),
                    0,
                    &mut required_bytes,
                    ptr::null_mut(),
                );
            }
            if required_bytes == 0 || required_bytes > 16_384 {
                continue;
            }
            let mut raw = vec![0u8; required_bytes as usize];
            let detail_ptr = raw.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
            unsafe {
                (*detail_ptr).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            }
            let mut dev_info: SP_DEVINFO_DATA = unsafe { zeroed() };
            dev_info.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            let ok = unsafe {
                SetupDiGetDeviceInterfaceDetailW(
                    hdev,
                    &iface_data,
                    detail_ptr,
                    required_bytes,
                    ptr::null_mut(),
                    &mut dev_info,
                )
            };
            if ok == 0 {
                continue;
            }

            let path_offset = std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath);
            let wide_slice = unsafe {
                std::slice::from_raw_parts(
                    raw.as_ptr().add(path_offset).cast::<u16>(),
                    (required_bytes as usize - path_offset) / 2,
                )
            };
            let disk_path = from_wide_nul(wide_slice);

            if query_storage_device_number(&disk_path) != Some(target_disk_num) {
                continue;
            }

            let anc = find_usb_hub_ancestor(dev_info.DevInst, &hubs).ok_or_else(|| {
                format!(
                    "Drive {upper}: (PhysicalDrive{target_disk_num}) is not attached to a USB Hub"
                )
            })?;
            let conn = query_child_connection(&anc, &devices, parse_usb_ids(&anc.usb_child_id))
                .ok_or_else(|| {
                    format!(
                        "Cannot query USB port speed for drive {upper}: ({}) under hub {}",
                        anc.usb_child_id, anc.hub_id
                    )
                })?;

            return Ok(DriveUsbLocation {
                drive_letter: upper,
                physical_drive_number: target_disk_num,
                usb_instance_id: anc.usb_child_id,
                parent_hub: anc.hub_id,
                speed: UsbSpeed::from_win_byte(conn.speed),
            });
        }

        Err(format!(
            "PhysicalDrive{target_disk_num} for drive {upper}: not found in GUID_DEVINTERFACE_DISK"
        ))
    }

    /// Returns `true` if a disk with `usb_instance_id` is still present in the PnP device tree.
    pub fn is_usb_device_present(usb_instance_id: &str) -> bool {
        let devices = enumerate_present_devices();
        devices
            .iter()
            .any(|d| d.instance_id.eq_ignore_ascii_case(usb_instance_id))
    }
}

#[cfg(windows)]
pub use win::{
    is_controlled_present, is_usb_device_present, query_controlled_bcd_device,
    resolve_drive_usb_location, scan_board_topology,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;

    #[test]
    fn packed_wdk_structs_match_exact_byte_sizes() {
        assert_eq!(size_of::<UsbDeviceDescriptor>(), 18);
        assert_eq!(size_of::<UsbNodeConnectionInfoExHeader>(), 35);
    }

    #[test]
    fn parses_vid_pid_rev_from_windows_pnp_ids() {
        let ids = parse_usb_ids(r"USB\VID_413D&PID_2108&REV_0201\6&1234&0&2").expect("parse");
        assert_eq!(ids.vid, 0x413D);
        assert_eq!(ids.pid, 0x2108);
        assert_eq!(ids.rev, Some(0x0201));

        let no_rev = parse_usb_ids(r"HID\VID_413D&PID_2107&MI_00").expect("parse");
        assert_eq!(no_rev.vid, 0x413D);
        assert_eq!(no_rev.pid, 0x2107);
        assert_eq!(no_rev.rev, None);
    }

    #[test]
    fn usb_speed_mapping_matches_wdk_enum() {
        assert_eq!(UsbSpeed::from_win_byte(0), UsbSpeed::LowSpeed);
        assert_eq!(UsbSpeed::from_win_byte(1), UsbSpeed::FullSpeed);
        assert_eq!(UsbSpeed::from_win_byte(2), UsbSpeed::HighSpeed);
        assert_eq!(UsbSpeed::from_win_byte(3), UsbSpeed::SuperSpeed);
        assert!(!UsbSpeed::FullSpeed.is_high_speed_or_faster());
        assert!(UsbSpeed::HighSpeed.is_high_speed_or_faster());
        assert!(UsbSpeed::SuperSpeed.is_high_speed_or_faster());
    }
}
