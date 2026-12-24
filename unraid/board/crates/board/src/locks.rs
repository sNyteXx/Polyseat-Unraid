//! Locks, always in the same order.
//!
//! If one thread holds a lock and wants a second one while another thread holds that one and wants the first, both wait for
//! ever, and soon everybody else does. It takes the wrong moment for that, and hardly a test meets it. What a test does
//! meet is that both orders are there, one after the other. In a debug build, which is what the tests run, the second one
//! is a fault that names both places.

use std::sync::{Mutex, TryLockError};

#[cfg(debug_assertions)]
pub use checked::{doze, lock};
#[cfg(not(debug_assertions))]
pub use plain::{doze, lock};

/// Whether nobody holds it just now.
pub fn free<T>(m: &Mutex<T>) -> bool {
    !matches!(m.try_lock(), Err(TryLockError::WouldBlock))
}

#[cfg(not(debug_assertions))]
mod plain {
    use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
    use std::time::Duration;

    /// A panic aborts the process, so a poisoned lock cannot be seen; this only saves the ceremony.
    pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Lets others have the lock until there is a call or the time is up.
    pub fn doze<'a, T>(
        call: &Condvar,
        held: MutexGuard<'a, T>,
        limit: Duration,
    ) -> MutexGuard<'a, T> {
        let woken = call.wait_timeout(held, limit);
        woken.unwrap_or_else(PoisonError::into_inner).0
    }
}

#[cfg(debug_assertions)]
mod checked {
    use std::any::type_name;
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};
    use std::ops::{Deref, DerefMut};
    use std::panic::Location;
    use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
    use std::time::Duration;

    /// Locks are told apart by the type of what is in them.
    type Name = &'static str;
    type Place = &'static Location<'static>;

    /// For each lock the ones that somebody has taken while they held it, and where.
    static AFTER: Mutex<BTreeMap<Name, BTreeMap<Name, String>>> = Mutex::new(BTreeMap::new());

    thread_local! {
        /// What this thread holds, and since where.
        static HELD: RefCell<Vec<(Name, Place)>> = const { RefCell::new(Vec::new()) };
    }

    /// Without the inner one only while it dozes.
    pub struct Guard<'a, T>(Option<MutexGuard<'a, T>>);

    impl<T> Deref for Guard<'_, T> {
        type Target = T;
        fn deref(&self) -> &T {
            self.0.as_deref().expect("held")
        }
    }

    impl<T> DerefMut for Guard<'_, T> {
        fn deref_mut(&mut self) -> &mut T {
            self.0.as_deref_mut().expect("held")
        }
    }

    impl<T> Drop for Guard<'_, T> {
        fn drop(&mut self) {
            // A thread that ends has forgotten it already.
            let _ = HELD.try_with(|held| {
                let mut held = held.borrow_mut();
                let last = held.iter().rposition(|h| h.0 == type_name::<T>());
                last.map(|i| held.remove(i));
            });
        }
    }

    #[track_caller]
    pub fn lock<T>(m: &Mutex<T>) -> Guard<'_, T> {
        let (name, here) = (type_name::<T>(), Location::caller());
        for (old, there) in HELD.with_borrow(Clone::clone) {
            if let Some(elsewhere) = note(old, name, here) {
                panic!(
                    "{name} is wanted at {here} and {old} held since {there}. Elsewhere it is the other way round: {elsewhere}"
                );
            }
        }
        let inner = m.lock().unwrap_or_else(PoisonError::into_inner);
        HELD.with_borrow_mut(|h| h.push((name, here)));
        Guard(Some(inner))
    }

    #[track_caller]
    pub fn doze<'a, T>(call: &Condvar, mut held: Guard<'a, T>, limit: Duration) -> Guard<'a, T> {
        let all = HELD.with_borrow(Vec::len);
        assert_eq!(all, 1, "asleep with another lock, {}", Location::caller());
        let woken = held.0.take().map(|g| call.wait_timeout(g, limit));
        held.0 = woken.map(|w| w.unwrap_or_else(PoisonError::into_inner).0);
        held
    }

    /// Remembers that `new` is wanted while `old` is held. If that was ever the other way round, perhaps with others in
    /// between: where.
    fn note(old: Name, new: Name, here: Place) -> Option<String> {
        let mut after = AFTER.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut seen, mut next) = (BTreeSet::new(), vec![(new, String::from("in itself"))]);
        while let Some((name, way)) = next.pop() {
            if name == old {
                return Some(way);
            }
            if seen.insert(name) {
                let all = after.get(name).into_iter().flatten();
                next.extend(all.map(|(then, place)| {
                    (*then, format!("{name} and then {then} at {place}; {way}"))
                }));
            }
        }
        let known = after.entry(old).or_default().entry(new);
        known.or_insert_with(|| here.to_string());
        None
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        struct A;
        struct B;
        struct C;

        /// What the fault says, if it is one.
        fn fault(f: impl FnOnce() + Send + 'static) -> String {
            let ended = std::thread::spawn(f).join();
            ended.map_or_else(|e| *e.downcast::<String>().unwrap(), |()| String::new())
        }

        #[test]
        fn both_orders_are_a_fault_without_the_wrong_moment() {
            static LOCKS: (Mutex<A>, Mutex<B>, Mutex<C>) =
                (Mutex::new(A), Mutex::new(B), Mutex::new(C));
            let (a, b, c) = (&LOCKS.0, &LOCKS.1, &LOCKS.2);
            for _ in 0..2 {
                let both = fault(|| drop((lock(a), lock(b))));
                assert_eq!(both, "");
                // Whoever has let go of one may take them in any order.
                assert_eq!(
                    fault(|| {
                        drop(lock(b));
                        drop(lock(a));
                    }),
                    ""
                );
            }
            let twice = fault(|| drop((lock(a), lock(a))));
            assert!(twice.contains("the other way round: in itself"), "{twice}");
            let turned = fault(|| drop((lock(b), lock(a))));
            assert!(turned.contains("tests::A is wanted at"), "{turned}");
            assert!(
                turned.contains("tests::A and then ") && turned.contains("locks.rs:"),
                "{turned}"
            );
            // With a third one in between nobody would see it by looking at any two of them.
            assert_eq!(fault(|| drop((lock(b), lock(c)))), "");
            assert!(fault(|| drop((lock(c), lock(a)))).contains("tests::B and then "));
        }

        #[test]
        fn nobody_sleeps_with_the_lock_of_another() {
            struct Mine;
            struct Yours;
            static LOCKS: (Mutex<Mine>, Mutex<Yours>, Condvar) =
                (Mutex::new(Mine), Mutex::new(Yours), Condvar::new());
            let nap = || drop(doze(&LOCKS.2, lock(&LOCKS.0), Duration::from_millis(1)));
            assert_eq!(fault(nap), "");
            let bad = fault(move || {
                let _yours = lock(&LOCKS.1);
                nap();
            });
            assert!(bad.contains("asleep with another lock"), "{bad}");
        }
    }
}
