//! What is read of the Python's side of the wire contract.

use velody_gateway::protocol::SERVER_VERSION;

#[test]
fn the_version_is_read_from_the_python() {
    let numbers: Vec<&str> = SERVER_VERSION.split('.').collect();
    assert_eq!(numbers.len(), 3, "{}", *SERVER_VERSION);
    assert!(numbers.iter().all(|number| number.parse::<u32>().is_ok()), "{}", *SERVER_VERSION);
}
