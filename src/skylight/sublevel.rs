use std::ffi::{CStr, c_char, c_int, c_void};
use std::mem::size_of;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{G_CONNECTION, SLSGetWindowSubLevel};

const SKYLIGHT_IMAGE: &[u8] =
    b"/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/SkyLight";
const CONNECTION_PORT_SYMBOL: &[u8] = b"_CGSGetConnectionPortById";

const MH_MAGIC_64: u32 = 0xfeed_facf;
const LC_SYMTAB: u32 = 0x2;
const LC_SEGMENT_64: u32 = 0x19;
const N_STAB: u8 = 0xe0;
const N_TYPE: u8 = 0x0e;
const N_SECT: u8 = 0x0e;

const REQ_PRE_TAHOE: i32 = 0x73c3;
const REQ_TAHOE_PLUS: i32 = 0x76e3;
const REPLY_ID_OFFSET: i32 = 100;
const MIG_BAD_ID: i32 = -303;

// MACH_MSGH_BITS_SET(MACH_MSG_TYPE_COPY_SEND=19, MACH_MSG_TYPE_MAKE_SEND_ONCE=21, 0, 0)
const MSGH_BITS_REQUEST: u32 = 0x1513;
// MACH_SEND_MSG | MACH_SEND_SYNC_OVERRIDE | MACH_SEND_PROPAGATE_QOS | MACH_RCV_MSG | MACH_RCV_SYNC_WAIT
const MACH_MSG_OPTIONS: i32 = 0x0030_4003;
const KERN_SUCCESS: i32 = 0;

#[repr(C)]
struct MachHeader64 {
    magic: u32,
    cputype: i32,
    cpusubtype: i32,
    filetype: u32,
    ncmds: u32,
    sizeofcmds: u32,
    flags: u32,
    reserved: u32,
}

#[repr(C)]
struct LoadCommand {
    cmd: u32,
    cmdsize: u32,
}

#[repr(C)]
struct SegmentCommand64 {
    cmd: u32,
    cmdsize: u32,
    segname: [u8; 16],
    vmaddr: u64,
    vmsize: u64,
    fileoff: u64,
    filesize: u64,
    maxprot: i32,
    initprot: i32,
    nsects: u32,
    flags: u32,
}

#[repr(C)]
struct SymtabCommand {
    cmd: u32,
    cmdsize: u32,
    symoff: u32,
    nsyms: u32,
    stroff: u32,
    strsize: u32,
}

#[repr(C)]
struct Nlist64 {
    n_strx: u32,
    n_type: u8,
    n_sect: u8,
    n_desc: u16,
    n_value: u64,
}

#[repr(C)]
struct MachMsgHeader {
    msgh_bits: u32,
    msgh_size: u32,
    msgh_remote_port: u32,
    msgh_local_port: u32,
    msgh_voucher_port: u32,
    msgh_id: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SubLevelReq {
    wid: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SubLevelRep {
    ret_code: i32,
    sub_level: i32,
}

#[repr(C)]
union SubLevelBody {
    req: SubLevelReq,
    rep: SubLevelRep,
}

#[repr(C)]
struct SubLevelMsg {
    header: MachMsgHeader,
    ndr: [u8; 8],
    body: SubLevelBody,
    trailer: [u32; 2],
}

const SEND_SIZE: u32 = (size_of::<MachMsgHeader>() + 8 + size_of::<SubLevelReq>()) as u32;
const MIN_REPLY_SIZE: u32 = (size_of::<MachMsgHeader>() + 8 + size_of::<SubLevelRep>()) as u32;
const RECV_SIZE: u32 = size_of::<SubLevelMsg>() as u32;

const _: () = {
    assert!(size_of::<MachMsgHeader>() == 24);
    assert!(SEND_SIZE == 36);
    assert!(MIN_REPLY_SIZE == 40);
    assert!(RECV_SIZE == 48);
};

unsafe extern "C" {
    static NDR_record: [u8; 8];
    fn _dyld_image_count() -> u32;
    fn _dyld_get_image_name(image_index: u32) -> *const c_char;
    fn _dyld_get_image_header(image_index: u32) -> *const MachHeader64;
    fn _dyld_get_image_vmaddr_slide(image_index: u32) -> isize;
    fn mig_get_special_reply_port() -> u32;
    fn mig_dealloc_special_reply_port(port: u32);
    fn mach_msg(
        msg: *mut MachMsgHeader,
        option: i32,
        send_size: u32,
        rcv_size: u32,
        rcv_name: u32,
        timeout: u32,
        notify: u32,
    ) -> i32;
    fn mach_msg_destroy(msg: *mut MachMsgHeader);
}

fn find_macho_symbol(target_image: &[u8], target_symbol: &[u8]) -> Option<*const c_void> {
    let count = unsafe { _dyld_image_count() };
    for index in 0..count {
        let name_ptr = unsafe { _dyld_get_image_name(index) };
        if name_ptr.is_null() {
            continue;
        }
        let name = unsafe { CStr::from_ptr(name_ptr) }.to_bytes();
        if name != target_image {
            continue;
        }
        let header_ptr = unsafe { _dyld_get_image_header(index) };
        if header_ptr.is_null() {
            return None;
        }
        let header = unsafe { &*header_ptr };
        if header.magic != MH_MAGIC_64 {
            return None;
        }
        let slide = unsafe { _dyld_get_image_vmaddr_slide(index) };
        let cmds_base = unsafe { header_ptr.add(1).cast::<u8>() };
        let mut offset = 0usize;
        let total_cmds = header.sizeofcmds as usize;
        let mut linkedit = None;
        let mut symtab = None;
        for _ in 0..header.ncmds {
            if offset + size_of::<LoadCommand>() > total_cmds {
                return None;
            }
            let cmd_ptr = unsafe { cmds_base.add(offset) };
            let cmd = unsafe { &*cmd_ptr.cast::<LoadCommand>() };
            let cmdsize = cmd.cmdsize as usize;
            if cmdsize < size_of::<LoadCommand>() || offset + cmdsize > total_cmds {
                return None;
            }
            if cmd.cmd == LC_SEGMENT_64 && cmdsize >= size_of::<SegmentCommand64>() {
                let seg = unsafe { &*cmd_ptr.cast::<SegmentCommand64>() };
                if seg.segname.starts_with(b"__LINKEDIT\0") {
                    linkedit = Some(seg);
                }
            } else if cmd.cmd == LC_SYMTAB && cmdsize >= size_of::<SymtabCommand>() {
                symtab = Some(unsafe { &*cmd_ptr.cast::<SymtabCommand>() });
            }
            offset += cmdsize;
        }
        let (Some(linkedit), Some(symtab)) = (linkedit, symtab) else {
            return None;
        };
        let base = linkedit.vmaddr.wrapping_sub(linkedit.fileoff).wrapping_add(slide as u64);
        let syms_ptr = base.wrapping_add(u64::from(symtab.symoff)) as usize as *const Nlist64;
        let strs_ptr = base.wrapping_add(u64::from(symtab.stroff)) as usize as *const u8;
        let strsize = symtab.strsize as usize;
        let target_len = target_symbol.len();
        for i in 0..symtab.nsyms as usize {
            let sym = unsafe { &*syms_ptr.add(i) };
            if sym.n_type & N_STAB != 0 || sym.n_type & N_TYPE != N_SECT {
                continue;
            }
            let strx = sym.n_strx as usize;
            if strx + target_len >= strsize {
                continue;
            }
            let slice = unsafe { std::slice::from_raw_parts(strs_ptr.add(strx), target_len + 1) };
            if &slice[..target_len] == target_symbol && slice[target_len] == 0 {
                let addr = sym.n_value.wrapping_add(slide as u64) as usize;
                return (addr != 0).then_some(addr as *const c_void);
            }
        }
        return None;
    }
    None
}

fn parse_os_major(version: &str) -> Option<u32> { version.split('.').next()?.parse().ok() }

fn request_id_for_major(major: u32) -> i32 {
    if major >= 26 {
        REQ_TAHOE_PLUS
    } else {
        REQ_PRE_TAHOE
    }
}

fn os_major_version() -> Option<u32> {
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.osproductversion".as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 || len == 0 {
        return None;
    }
    let end = buf[..len].iter().position(|&b| b == 0).unwrap_or(len);
    std::str::from_utf8(&buf[..end]).ok().and_then(parse_os_major)
}

struct MigBackend {
    port: u32,
    request_id: i32,
}

static MIG_SUPPORTED: AtomicBool = AtomicBool::new(true);

fn mig_backend() -> Option<&'static MigBackend> {
    static BACKEND: OnceLock<Option<MigBackend>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            type GetPort = unsafe extern "C" fn(c_int) -> u32;
            let addr = find_macho_symbol(SKYLIGHT_IMAGE, CONNECTION_PORT_SYMBOL)?;
            let get_port: GetPort = unsafe { std::mem::transmute(addr) };
            let port = unsafe { get_port(*G_CONNECTION) };
            if port == 0 {
                return None;
            }
            let major = os_major_version()?;
            Some(MigBackend {
                port,
                request_id: request_id_for_major(major),
            })
        })
        .as_ref()
}

/// Query a window's sublevel across processes without relying on SkyLight's
/// client-side `SLSGetWindowSubLevel` wrapper (which returns 0 for non-owned
/// windows on macOS 14/15 and 26.1+). Falls back to `SLSGetWindowSubLevel` if
/// the MIG message ID changes on a future macOS release.
pub fn window_sublevel(wid: u32) -> i32 {
    if MIG_SUPPORTED.load(Ordering::Relaxed)
        && let Some(backend) = mig_backend()
    {
        let local_port = unsafe { mig_get_special_reply_port() };
        let mut msg = SubLevelMsg {
            header: MachMsgHeader {
                msgh_bits: MSGH_BITS_REQUEST,
                msgh_size: SEND_SIZE,
                msgh_remote_port: backend.port,
                msgh_local_port: local_port,
                msgh_voucher_port: 0,
                msgh_id: backend.request_id,
            },
            ndr: unsafe { NDR_record },
            body: SubLevelBody { req: SubLevelReq { wid } },
            trailer: [0; 2],
        };
        let kr = unsafe {
            mach_msg(
                &mut msg.header,
                MACH_MSG_OPTIONS,
                SEND_SIZE,
                RECV_SIZE,
                local_port,
                0,
                0,
            )
        };
        if kr != KERN_SUCCESS {
            unsafe { mig_dealloc_special_reply_port(local_port) };
        } else if msg.header.msgh_id != backend.request_id + REPLY_ID_OFFSET {
            unsafe { mach_msg_destroy(&mut msg.header) };
            MIG_SUPPORTED.store(false, Ordering::Relaxed);
        } else {
            let rep = unsafe { msg.body.rep };
            if msg.header.msgh_size >= MIN_REPLY_SIZE && rep.ret_code == 0 {
                return rep.sub_level;
            }
            if rep.ret_code == MIG_BAD_ID {
                MIG_SUPPORTED.store(false, Ordering::Relaxed);
            } else {
                return 0;
            }
        }
    }
    unsafe { SLSGetWindowSubLevel(*G_CONNECTION, wid) }
}

#[cfg(test)]
mod tests {
    use cgs::compositor::CgsWindow;
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    use super::*;

    #[test]
    fn os_version_maps_to_expected_mig_request_id() {
        assert_eq!(parse_os_major("15.4.1"), Some(15));
        assert_eq!(parse_os_major("26.1"), Some(26));
        assert_eq!(parse_os_major("27.2.1"), Some(27));
        assert_eq!(request_id_for_major(14), REQ_PRE_TAHOE);
        assert_eq!(request_id_for_major(15), REQ_PRE_TAHOE);
        assert_eq!(request_id_for_major(26), REQ_TAHOE_PLUS);
        assert_eq!(request_id_for_major(27), REQ_TAHOE_PLUS);
    }

    #[test]
    fn resolves_skylight_connection_port_symbol() {
        assert!(
            find_macho_symbol(SKYLIGHT_IMAGE, CONNECTION_PORT_SYMBOL).is_some(),
            "expected _CGSGetConnectionPortById in SkyLight"
        );
    }

    #[test]
    #[ignore = "requires an unlocked macOS desktop"]
    fn mig_sublevel_reads_window_sublevel_and_handles_invalid_wid() {
        assert!(
            mig_backend().is_some(),
            "SkyLight connection port should resolve"
        );
        let frame = CGRect::new(CGPoint::ZERO, CGSize::new(10., 10.));
        let window = CgsWindow::new(frame).expect("create test CgsWindow");
        for expected in [-20, -1, 0, 3, 15] {
            window.set_sublevel(expected).expect("set sublevel");
            assert_eq!(window_sublevel(window.id()), expected);
        }
        assert!(MIG_SUPPORTED.load(Ordering::Relaxed));
        // Invalid WIDs should return 0 without disabling the MIG backend.
        assert_eq!(window_sublevel(0), 0);
        assert!(MIG_SUPPORTED.load(Ordering::Relaxed));
    }
}
