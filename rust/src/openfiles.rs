//! The open sockets and pipes of a process as `lsof -F pftdn` names them (kind, device, name), which the tool-server
//! rule reads to tell a copy that connected from one that never did. Read from the kernel (libproc); no program starts.
//! A process whose descriptors the kernel refuses (another owner's) is left out of the answer, never shown as empty.

use crate::shapes::OpenFile;
use crate::sys::{self, FdKind};
use crate::types::Process;
use std::collections::HashMap;

// `socket_fdinfo`: `proc_fileinfo` (24 bytes), then `socket_info`, which starts with its `vinfo_stat` (136 bytes),
// then `soi_so` (this socket's address) and `soi_pcb`. `soi_kind` and the protocol part are placed as in `listeners.rs`.
const SOCKET_INFO: usize = 24 + 136;
const OFF_SO: usize = SOCKET_INFO;
const OFF_KIND: usize = SOCKET_INFO + 96;
const OFF_PROTO: usize = SOCKET_INFO + 104;
const SOCKINFO_IN: i32 = 1;
const SOCKINFO_TCP: i32 = 2;
const SOCKINFO_UN: i32 = 3;
/// `in_sockinfo` starts with the foreign port (`insi_fport`); a nonzero one is a connected socket.
const OFF_FPORT: usize = OFF_PROTO;
/// `tcp_sockinfo`: the `in_sockinfo` (80 bytes), then `tcpsi_state`.
const OFF_TCP_STATE: usize = OFF_PROTO + 80;
const TSI_S_ESTABLISHED: i32 = 4;
/// `un_sockinfo`: the peer socket (`unsi_conn_so`), the peer's pcb, then the bound `sockaddr_un` (length, family, path).
const OFF_UN_PEER: usize = OFF_PROTO;
const OFF_UN_PATH: usize = OFF_PROTO + 16 + 2;
// `pipe_fdinfo`: `proc_fileinfo` (24 bytes), then `pipe_info`: `pipe_stat` (136 bytes), `pipe_handle`, `pipe_peerhandle`.
const OFF_PIPE_HANDLE: usize = 24 + 136;
const OFF_PIPE_PEER: usize = OFF_PIPE_HANDLE + 8;

fn int_at(b: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_ne_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn word_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_ne_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn hex(v: u64) -> String {
    format!("0x{v:x}")
}

/// The open file a raw socket record shows: a network socket with a foreign end or an established connection names
/// `a->b`; a local socket with a peer names `->0x<peer>` and its own address as device. `None` for a kind not read.
pub fn socket_file(b: &[u8]) -> Option<OpenFile> {
    match int_at(b, OFF_KIND)? {
        k @ (SOCKINFO_IN | SOCKINFO_TCP) => {
            let connected = int_at(b, OFF_FPORT)? != 0
                || (k == SOCKINFO_TCP && int_at(b, OFF_TCP_STATE) == Some(TSI_S_ESTABLISHED));
            Some(OpenFile {
                kind: "IPv4".into(),
                dev: String::new(),
                name: if connected { "local->remote" } else { "*:0" }.into(),
            })
        }
        SOCKINFO_UN => {
            let peer = word_at(b, OFF_UN_PEER)?;
            let name = if peer != 0 {
                format!("->{}", hex(peer))
            } else {
                let path = b.get(OFF_UN_PATH..OFF_UN_PATH + 104).unwrap_or(&[]);
                let end = path.iter().position(|&c| c == 0).unwrap_or(path.len());
                String::from_utf8_lossy(&path[..end]).into_owned()
            };
            Some(OpenFile {
                kind: "unix".into(),
                dev: hex(word_at(b, OFF_SO)?),
                name,
            })
        }
        _ => None,
    }
}

/// The open file a raw pipe record shows: its own handle as device, its other end as `->0x<peer>`.
pub fn pipe_file(b: &[u8]) -> Option<OpenFile> {
    let own = word_at(b, OFF_PIPE_HANDLE)?;
    let peer = word_at(b, OFF_PIPE_PEER)?;
    Some(OpenFile {
        kind: "PIPE".into(),
        dev: hex(own),
        name: if peer != 0 {
            format!("->{}", hex(peer))
        } else {
            String::new()
        },
    })
}

/// The sockets and pipes of each process given, by pid. A process whose list cannot be read is not in the answer.
pub fn open_files(procs: &[Process]) -> HashMap<i32, Vec<OpenFile>> {
    let mut out = HashMap::new();
    for p in procs {
        let mut files = Vec::new();
        let listed = sys::for_each_fd(p.pid, &mut |kind, b| {
            let f = match kind {
                FdKind::Socket => socket_file(b),
                FdKind::Pipe => pipe_file(b),
            };
            files.extend(f);
        });
        if listed {
            out.insert(p.pid, files);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(kind: i32) -> Vec<u8> {
        let mut b = vec![0u8; 792];
        b[OFF_KIND..OFF_KIND + 4].copy_from_slice(&kind.to_ne_bytes());
        b
    }

    #[test]
    fn a_network_socket_names_a_connection_only_with_a_foreign_port_or_an_established_state() {
        let mut b = rec(SOCKINFO_TCP);
        assert!(!socket_file(&b).unwrap().name.contains("->"));
        b[OFF_TCP_STATE..OFF_TCP_STATE + 4].copy_from_slice(&TSI_S_ESTABLISHED.to_ne_bytes());
        assert!(socket_file(&b).unwrap().name.contains("->"));
        let mut u = rec(SOCKINFO_IN);
        u[OFF_FPORT..OFF_FPORT + 4].copy_from_slice(&53i32.to_ne_bytes());
        assert!(socket_file(&u).unwrap().name.contains("->"));
    }

    #[test]
    fn a_local_socket_names_its_peer_and_a_listener_names_its_path() {
        let mut b = rec(SOCKINFO_UN);
        b[OFF_SO..OFF_SO + 8].copy_from_slice(&0xabcu64.to_ne_bytes());
        b[OFF_UN_PEER..OFF_UN_PEER + 8].copy_from_slice(&0xdefu64.to_ne_bytes());
        let f = socket_file(&b).unwrap();
        assert_eq!(
            (f.kind.as_str(), f.dev.as_str(), f.name.as_str()),
            ("unix", "0xabc", "->0xdef")
        );
        let mut l = rec(SOCKINFO_UN);
        l[OFF_UN_PATH..OFF_UN_PATH + 6].copy_from_slice(b"/tmp/x");
        assert_eq!(socket_file(&l).unwrap().name, "/tmp/x");
        assert!(socket_file(&rec(9)).is_none());
        assert!(socket_file(&[0u8; 8]).is_none());
    }

    #[test]
    fn a_pipe_names_its_own_handle_and_its_other_end() {
        let mut b = vec![0u8; 192];
        b[OFF_PIPE_HANDLE..OFF_PIPE_HANDLE + 8].copy_from_slice(&0x10u64.to_ne_bytes());
        b[OFF_PIPE_PEER..OFF_PIPE_PEER + 8].copy_from_slice(&0x20u64.to_ne_bytes());
        let f = pipe_file(&b).unwrap();
        assert_eq!(
            (f.kind.as_str(), f.dev.as_str(), f.name.as_str()),
            ("PIPE", "0x10", "->0x20")
        );
        assert!(pipe_file(&[0u8; 4]).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_real_pipe_to_a_child_shows_each_end_naming_the_other() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let procs = [
            Process {
                pid: std::process::id() as i32,
                ..Process::default()
            },
            Process {
                pid: child.id() as i32,
                ..Process::default()
            },
        ];
        let files = open_files(&procs);
        let _ = child.kill();
        let _ = child.wait();
        let mine: Vec<&OpenFile> = files[&procs[0].pid]
            .iter()
            .filter(|f| f.kind == "PIPE")
            .collect();
        let theirs: Vec<&OpenFile> = files[&procs[1].pid]
            .iter()
            .filter(|f| f.kind == "PIPE")
            .collect();
        assert!(theirs
            .iter()
            .any(|c| mine.iter().any(|m| c.name == format!("->{}", m.dev))));
    }
}
