//! Constrained pathname resolution for openat2.

use alloc::{borrow::ToOwned, collections::VecDeque, string::String, sync::Arc, vec::Vec};

use axfs_ng_vfs::{Location, MutationCredentials, NodePermission, NodeType, VfsError, VfsResult};

use super::{OpenOptions, OpenResult};
use crate::fs_core::{FsContext, SYMLINKS_MAX};

bitflags::bitflags! {
    /// Path lookup restrictions, using the Linux openat2 ABI values.
    #[derive(Clone, Copy, Debug)]
    pub struct ResolveFlags: u64 {
        /// Reject mount transitions in either direction.
        const NO_XDEV = 0x01;
        /// Reject symlinks unless opening the final link itself.
        const NO_SYMLINKS = 0x04;
        /// Reject absolute paths and traversal above the starting directory.
        const BENEATH = 0x08;
        /// Treat the starting directory as a temporary root.
        const IN_ROOT = 0x10;
    }
}

// Keep terminal slashes and dots significant, including inside link targets.
// An empty component at the front encodes an absolute path.
fn prepend(path: &str, pending: &mut VecDeque<String>) {
    if path.ends_with('/') {
        pending.push_front(".".to_owned());
    }
    for name in path.rsplit('/').filter(|name| !name.is_empty()) {
        pending.push_front(name.to_owned());
    }
    if path.starts_with('/') {
        pending.push_front(String::new());
    }
}

impl OpenOptions {
    /// Opens a path under the supplied lookup restrictions and credentials.
    /// Relative symlinks share both the anchor and the link budget with the
    /// original request. No unrestricted second lookup follows the walk.
    pub fn open_scoped(
        &self,
        fs: &FsContext,
        path: &str,
        flags: ResolveFlags,
        cred: &MutationCredentials<'_>,
    ) -> VfsResult<OpenResult> {
        if !self.is_valid() || flags.contains(ResolveFlags::BENEATH | ResolveFlags::IN_ROOT) {
            return Err(VfsError::InvalidInput);
        }
        if path.is_empty() {
            return Err(VfsError::NotFound);
        }
        let anchor = fs.current_dir();
        let confined = flags.intersects(ResolveFlags::BENEATH | ResolveFlags::IN_ROOT);
        // A leading slash chooses the starting point. Only later absolute
        // symlink targets can cross from the current mount back to the root.
        let mut dir = if path.starts_with('/') && !confined {
            fs.root_dir().clone()
        } else {
            anchor.clone()
        };
        // Pop previously traversed locations rather than trusting parent()
        // after a concurrent rename to a directory outside the anchor.
        let mut parents = Vec::new();
        let mut pending = VecDeque::new();
        prepend(path, &mut pending);
        let mut links = 0;
        let check_mount = |from: &Location, to: &Location| {
            if flags.contains(ResolveFlags::NO_XDEV)
                && !Arc::ptr_eq(from.mountpoint(), to.mountpoint())
            {
                return Err(VfsError::CrossesDevices);
            }
            Ok(())
        };

        while let Some(name) = pending.pop_front() {
            if name.is_empty() {
                if flags.contains(ResolveFlags::BENEATH) {
                    return Err(VfsError::CrossesDevices);
                }
                let root = if confined { anchor } else { fs.root_dir() };
                check_mount(&dir, root)?;
                dir = root.clone();
                parents.clear();
                continue;
            }
            fs.check_search_path(&dir, fs.permission_boundary(), cred)?;
            match name.as_str() {
                "." => continue,
                ".." => {
                    let parent = if confined {
                        match parents.pop() {
                            Some(parent) => parent,
                            None if flags.contains(ResolveFlags::IN_ROOT) => continue,
                            None => return Err(VfsError::CrossesDevices),
                        }
                    } else if fs.is_process_root(&dir) {
                        continue;
                    } else {
                        dir.parent().unwrap_or_else(|| fs.root_dir().clone())
                    };
                    check_mount(&dir, &parent)?;
                    dir = parent;
                    continue;
                }
                _ => {}
            }
            let last = pending.is_empty();
            let next = match dir.lookup_no_follow(&name) {
                Ok(loc) => loc,
                Err(VfsError::NotFound) if last && (self.create || self.create_new) => {
                    fs.check_mutation_parent_with_search(&dir, &[], cred)?;
                    // A non-exclusive creator may lose to another creator.
                    // A winning entry still needs the normal mount and link checks.
                    let (loc, created) = dir.open_file_with_status(
                        &name,
                        &axfs_ng_vfs::OpenOptions {
                            create: true,
                            create_new: self.create_new,
                            node_type: self.node_type,
                            permission: NodePermission::from_bits_truncate(self.mode as _),
                            user: self.user,
                        },
                    )?;
                    if created {
                        check_mount(&dir, &loc)?;
                        return self._open(loc, cred, true);
                    }
                    loc
                }
                Err(err) => return Err(err),
            };
            check_mount(&dir, &next)?;
            if last && self.create_new {
                return Err(VfsError::AlreadyExists);
            }
            if next.node_type() == NodeType::Symlink {
                if last && self.no_follow && self.path {
                    return self._open(next, cred, false);
                }
                if flags.contains(ResolveFlags::NO_SYMLINKS) || links >= SYMLINKS_MAX {
                    return Err(VfsError::FilesystemLoop);
                }
                if last && self.no_follow {
                    return Err(VfsError::FilesystemLoop);
                }
                links += 1;
                let target = next.read_link()?;
                if target.is_empty() {
                    return Err(VfsError::NotFound);
                }
                prepend(&target, &mut pending);
                continue;
            }
            if last {
                return self._open(next, cred, false);
            }
            next.check_is_dir()?;
            if confined {
                parents.push(dir);
            }
            dir = next;
        }
        if self.create_new {
            return Err(VfsError::AlreadyExists);
        }
        self._open(dir, cred, false)
    }
}
