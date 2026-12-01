1-

mod suggest;
mod tray;
mod updater;

mod suggest;
mod translate;
mod tray;
mod updater;

2-

    injector::init_injector_state(Arc::clone(&state));
    suggest::start_suggest_engine();
    hook::start_hook_engine(Arc::clone(&state));

    injector::init_injector_state(Arc::clone(&state));
    suggest::start_suggest_engine();
    translate::start_translate_engine(Arc::clone(&state));
    hook::start_hook_engine(Arc::clone(&state));

3-

    for _ in 0..40 {
        if !injector::is_busy() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }

    for _ in 0..40 {
        if !injector::is_busy() && !translate::is_busy() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }