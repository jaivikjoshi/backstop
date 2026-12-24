use backstop_core::{Book, Side};

#[test]
fn fifo_within_level() {
    let mut b = Book::new(1 << 12, 4);
    let ids: Vec<_> = (0..3).map(|i| b.insert(Side::Bid, 100, 5, i)).collect();
    for id in ids {
        assert_eq!(b.front(100), Some(id));
        b.cancel(id).unwrap();
    }
    assert_eq!(b.front(100), None);
    assert_eq!(b.best_bid(), None);
}

#[test]
fn best_price_after_sparse_cancel() {
    let mut b = Book::new(1 << 21, 4);
    b.insert(Side::Ask, 2_000_000, 1, 0);
    let near = b.insert(Side::Ask, 5, 1, 0);
    assert_eq!(b.best_ask(), Some(5));
    b.cancel(near).unwrap();
    assert_eq!(b.best_ask(), Some(2_000_000));

    let mut b = Book::new(1 << 21, 4);
    b.insert(Side::Bid, 5, 1, 0);
    let near = b.insert(Side::Bid, 2_000_000, 1, 0);
    b.cancel(near).unwrap();
    assert_eq!(b.best_bid(), Some(5));
}

#[test]
fn stale_order_id_is_rejected() {
    let mut b = Book::new(1 << 12, 4);
    let old = b.insert(Side::Bid, 10, 1, 0);
    b.cancel(old).unwrap();
    let new = b.insert(Side::Bid, 11, 1, 0);
    assert_ne!(old, new);
    assert!(b.cancel(old).is_none());
    assert!(b.get(new).is_some());
}

#[test]
fn reduce_keeps_queue_place_and_level_total() {
    let mut b = Book::new(1 << 12, 4);
    let a = b.insert(Side::Ask, 50, 10, 1);
    b.insert(Side::Ask, 50, 7, 2);
    b.reduce(a, 4);
    assert_eq!(b.front(50), Some(a));
    assert_eq!(b.level_qty(50), 13);
    b.check().unwrap();
}
