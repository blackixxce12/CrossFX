//! The threaded server (design §8.1, "server").

use super::*;

#[test]
fn the_last_port_leads_and_every_candidate_comes_once() {
    assert_eq!(port_order(None), [27463, 21463, 23463, 25463]);
    assert_eq!(port_order(Some(27463)), [27463, 21463, 23463, 25463]);
    assert_eq!(port_order(Some(23463)), [23463, 27463, 21463, 25463]);
    assert_eq!(port_order(Some(25463)), [25463, 27463, 21463, 23463]);
    // A port that is not a candidate is ignored: the scripts would never search it.
    assert_eq!(port_order(Some(8080)), [27463, 21463, 23463, 25463]);
    assert_eq!(port_order(Some(0)), [27463, 21463, 23463, 25463]);
}
