//! Builtins of the sh family, for completion (SCL-33): what their arguments are, and their
//! options, which no manual page documents one by one. Each adapter's dialect lists the ones its
//! shell has (ARC-05).

use super::words::{Builtin, Takes};

pub const CD: Builtin = Builtin {
    name: "cd",
    takes: Takes::Directories,
    options: &[
        (&["-L"], "Follow symbolic links (the default)"),
        (&["-P"], "Use the physical directory, resolving symbolic links"),
    ],
};

pub const PUSHD: Builtin = Builtin {
    name: "pushd",
    ..CD
};

pub const ECHO: Builtin = Builtin {
    name: "echo",
    takes: Takes::Other,
    options: &[
        (&["-n"], "Do not print the trailing newline"),
        (&["-e"], "Interpret backslash escapes"),
        (&["-E"], "Do not interpret backslash escapes"),
    ],
};

pub const EXPORT: Builtin = Builtin {
    name: "export",
    takes: Takes::Variables,
    options: &[(&["-p"], "List exported variables")],
};

pub const UNSET: Builtin = Builtin {
    name: "unset",
    takes: Takes::Variables,
    options: &[(&["-f"], "Unset functions"), (&["-v"], "Unset variables")],
};

pub const READONLY: Builtin = Builtin {
    name: "readonly",
    takes: Takes::Variables,
    options: &[],
};

pub const TYPE: Builtin = Builtin {
    name: "type",
    takes: Takes::Commands,
    options: &[
        (&["-a"], "List every place the name is found"),
        (&["-p"], "Print the file that would run"),
    ],
};

pub const KILL: Builtin = Builtin {
    name: "kill",
    takes: Takes::Other,
    options: &[
        (&["-l"], "List signal names"),
        (&["-s"], "Send the named signal"),
    ],
};

pub const JOBS: Builtin = Builtin {
    name: "jobs",
    takes: Takes::Other,
    options: &[
        (&["-l"], "List process IDs too"),
        (&["-p"], "List process group IDs only"),
    ],
};

pub const WHENCE: Builtin = Builtin {
    name: "whence",
    takes: Takes::Commands,
    options: &[],
};

pub const WHERE: Builtin = Builtin {
    name: "where",
    ..WHENCE
};
