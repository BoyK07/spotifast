//! What the owner approved for a plugin, against what its manifest asks for.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval {
    /// The manifest asks for nothing.
    NotNeeded,
    /// Asked for, no decision yet (or the manifest asks for more than was
    /// approved).
    Pending,
    Granted,
    Denied,
}

/// `stored` is the host list saved with the owner's decision: `None` before
/// any decision, empty after a denial.
pub fn approval(declared: &[String], stored: Option<&[String]>) -> Approval {
    if declared.is_empty() {
        return Approval::NotNeeded;
    }
    match stored {
        None => Approval::Pending,
        Some([]) => Approval::Denied,
        Some(granted) if declared.iter().all(|host| granted.contains(host)) => Approval::Granted,
        Some(_) => Approval::Pending,
    }
}

/// The same for a yes-or-no permission: `stored` is `None` before any
/// decision.
pub fn flag_approval(declared: bool, stored: Option<bool>) -> Approval {
    match (declared, stored) {
        (false, _) => Approval::NotNeeded,
        (true, None) => Approval::Pending,
        (true, Some(true)) => Approval::Granted,
        (true, Some(false)) => Approval::Denied,
    }
}

/// The hosts a plugin may reach right now.
pub fn allowed_hosts(declared: &[String], stored: Option<&[String]>) -> Vec<String> {
    match approval(declared, stored) {
        Approval::Granted => declared.to_vec(),
        _ => Vec::new(),
    }
}
