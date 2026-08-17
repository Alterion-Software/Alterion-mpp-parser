fn main() {
    let path = std::env::args().nth(1).expect("usage: dump <file.mpp>");
    match alterion_mpp_parser::read(&path) {
        Err(e) => println!("ERROR: {e}"),
        Ok(plan) => {
            for w in &plan.warnings { println!("warning: {w}"); }
            let rows = plan.ordered_tasks();
            let links: usize = rows.iter().map(|t| t.predecessors.len()).sum();
            println!("tasks {} | named {} | dated {} | links {} | resources {} | bookings {}",
                rows.len(),
                rows.iter().filter(|t| t.name.is_some()).count(),
                rows.iter().filter(|t| t.start.is_some()).count(),
                links, plan.resources.len(), plan.bookings.len());
            let by_uid: std::collections::HashMap<u32, &str> = rows.iter()
                .map(|t| (t.uid, t.name.as_deref().unwrap_or("-"))).collect();
            println!("\nlinks:");
            for t in rows.iter().filter(|t| !t.predecessors.is_empty()).take(10) {
                for p in &t.predecessors {
                    println!("  {:?} <- {:?} ({:?}, lag {}m)",
                        t.name.as_deref().unwrap_or("-"),
                        by_uid.get(&p.uid).copied().unwrap_or("?"), p.kind, p.lag_minutes);
                }
            }
            println!("\nresources:");
            for r in plan.resources.iter().take(8) { println!("  {:?}", r.name); }
        }
    }
}
