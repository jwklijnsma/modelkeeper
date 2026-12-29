mod install;
mod prune;
mod server;
mod sync;
mod user;

use laravel::schedule::{self, Schedule};

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    schedule.call(sync::sync_once).every_minute();
    schedule.call(sync::check_servers).every_five_minutes();
    schedule.call(prune::prune).daily();
}
