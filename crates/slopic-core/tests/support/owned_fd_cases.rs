use slopic_core::diagnostic::Diagnostic;
use slopic_core::package::{analyze_package, PackageInput, PackageSource};
use slopic_core::{CompileOptions, LanguageItems};

pub const PROTOCOL: &str = r#"
(struct OwnedFd ())
(export OwnedFd)
(extern "sl_rt_fd_adopt" (adopt-fd (descriptor i64)) -> OwnedFd)
(extern "sl_rt_fd_number" (borrow-fd (descriptor &OwnedFd)) -> i64)
(extern "sl_rt_fd_close" (close-fd (descriptor OwnedFd)) -> i64)
"#;

pub fn file(namespace: Option<&str>, module: &str, source: &str) -> PackageSource {
    PackageSource {
        path: format!("{}/{module}.slp", namespace.unwrap_or("root")),
        namespace: namespace.map(str::to_owned),
        module: module.into(),
        source: source.into(),
    }
}

pub fn options(optimize: bool, target: &str) -> CompileOptions {
    CompileOptions {
        target: target.into(),
        optimize,
        language_items: LanguageItems {
            option: Some("core:option:Option".into()),
            result: Some("core:result:Result".into()),
            result_ok: Some("core:result:Ok".into()),
            result_err: Some("core:result:Err".into()),
        },
        ..CompileOptions::default()
    }
}

pub fn input(source: &str, sdk: &str) -> PackageInput {
    let mut files = slopic_core::std_package_sources(slopic_core::CORE_PACKAGE);
    files.push(file(Some("std"), "io", sdk));
    files.push(file(None, "main", source));
    PackageInput {
        name: "owned-fd-contract".into(),
        entry_module: "main".into(),
        files,
    }
}

pub fn diagnostics(name: &str, source: &str) -> Vec<Diagnostic> {
    let mut package = if name.starts_with("owned-fd-sdk-dial-") {
        let mut files = slopic_core::std_package_sources(slopic_core::STD_PACKAGE);
        files
            .iter_mut()
            .find(|file| file.namespace.as_deref() == Some("std") && file.module == "net:wait")
            .unwrap()
            .source = source.into();
        files.push(file(None, "main", "(fn main () -> i64 0)"));
        PackageInput {
            name: "dial-sdk-refusal".into(),
            entry_module: "main".into(),
            files,
        }
    } else if name.starts_with("owned-fd-sdk-tcp-") {
        let mut files = slopic_core::std_package_sources(slopic_core::STD_PACKAGE);
        // These isolated declaration fixtures do not define the network data
        // imported by net:wait; that unrelated module is not their subject.
        files.retain(|file| {
            !(file.namespace.as_deref() == Some("std") && file.module == "net:wait")
        });
        files
            .iter_mut()
            .find(|file| file.namespace.as_deref() == Some("std") && file.module == "net")
            .unwrap()
            .source = source.into();
        files.push(file(None, "main", "(fn main () -> i64 0)"));
        PackageInput {
            name: "tcp-sdk-refusal".into(),
            entry_module: "main".into(),
            files,
        }
    } else if name.starts_with("owned-fd-sdk-net-") {
        let mut package = input("(fn main () -> i64 0)", PROTOCOL);
        package.files.push(file(
            Some("std"),
            "net",
            include_str!("../../../../std/std/net.slp"),
        ));
        package.files.push(file(Some("std"), "net:wait", source));
        package
    } else if name.starts_with("owned-fd-sdk-wait-") {
        let mut package = input("(fn main () -> i64 0)", PROTOCOL);
        package.files.push(file(Some("std"), "io:wait", source));
        package
    } else if name.starts_with("owned-fd-sdk-") {
        input("(fn main () -> i64 0)", source)
    } else {
        input(source, PROTOCOL)
    };
    if name.starts_with("owned-fd-sdk-") {
        let module = if name.starts_with("owned-fd-sdk-dial-") {
            "net:wait"
        } else if name.starts_with("owned-fd-sdk-tcp-") {
            "net"
        } else if name.starts_with("owned-fd-sdk-net-") {
            "net:wait"
        } else if name.starts_with("owned-fd-sdk-wait-") {
            "io:wait"
        } else {
            "io"
        };
        let sdk = package
            .files
            .iter_mut()
            .find(|file| file.namespace.as_deref() == Some("std") && file.module == module)
            .unwrap();
        sdk.path = name.into();
    } else {
        package.files.last_mut().unwrap().path = name.into();
    }
    let analysis = analyze_package(&package, &options(false, "x86_64-unknown-linux-gnu"));
    assert!(
        analysis.program.is_none(),
        "new owned-fd refusal must fail: {name}"
    );
    analysis.diagnostics
}
