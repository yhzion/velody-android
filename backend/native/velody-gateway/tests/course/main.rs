//! The S judge of G5, G22 and G28: the scripts of `tests/scripts` are run on the slices, on a clock moved by hand, with
//! everything around them played, and what is sent and kept, and when, is compared with what the Python did with the same
//! scripts (`NAME.trace.json`, written by `W3/servers/judge/gateway_s/record.py`).

// what a test cannot read is a failed test: clippy knows these modules for tests
#[cfg(test)]
mod harness;
#[cfg(test)]
mod navigation;
#[cfg(test)]
mod side_talk;
#[cfg(test)]
mod speech;
#[cfg(test)]
mod support;
#[cfg(test)]
mod teaching;
