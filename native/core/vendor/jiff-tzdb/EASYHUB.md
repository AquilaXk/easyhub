# jiff-tzdb 0.1.9 carrying IANA tzdata 2025b, for EasyHub

This is jiff-tzdb 0.1.9 as published on crates.io (Unlicense OR MIT, `UNLICENSE` and
`LICENSE-MIT`), vendored with the `concatenated-zoneinfo.dat` and `tzname.rs` of jiff-tzdb 0.1.4
so that the embedded zoneinfo stays at tzdata 2025b. EasyHub's JavaScript `Date` and scheduler
time-zone behavior is pinned to 2025b (the version the replaced zone crate carried and the ICU
data in `easyhub-js` is pinned to); a newer jiff-tzdb changes zone rules and names. Everything
else, including the crate version required by jiff's dependency, is unchanged. native/core and the standalone
easyhub-spawn and easyhub-main-native workspaces patch crates.io's jiff-tzdb with this copy.
