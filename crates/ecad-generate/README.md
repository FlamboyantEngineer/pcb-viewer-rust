# ecad-generate

What a program needs to know of a generator, and nothing about what it makes: the list of its parameters, and a call
that turns values into a footprint. One form, one agent tool and one preview then work for every generator.

A generator implements `Generator`. A program calls `run`, which fills in the defaults, refuses values that do not
fit with a diagnostic for each, and returns a footprint as a `Board`, its terminals, electrical figures and warnings. The
writers of [kicad-tools-rust](https://github.com/FlamboyantEngineer/kicad-tools-rust) and
[altium-tools-rust](https://github.com/FlamboyantEngineer/altium-tools-rust) take that board as it is.

A program lists its generators when it is built. There are no plug-ins that are loaded at run time.

The feature `serde` (on) reads and writes values, and writes parameters and results.

- Specification: [GENERATE](../../specs/GENERATE.md)
- Part of [PCB Viewer Rust](../../README.md).

Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
