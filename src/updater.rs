1-

    for _ in 0..40 {
        if !injector::is_busy() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }

    for _ in 0..40 {
        if !injector::is_busy() && !crate::translate::is_busy() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }