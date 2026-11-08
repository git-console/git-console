import sys
# usage: probe_jobs.py <worktree>/crates/core/src/cache/mod.rs
# Logs each cache job (thread, closure type, queue wait, duration in us)
# to stderr when NGT_PROBE_JOBS is set. A probe: restore the file after.
p=sys.argv[1]
s=open(p).read()
a='''            .send(Box::new(move |conn: Result<&mut Connection>| {
                if skip_if_left && job_left.load(Ordering::Relaxed) {
                    return;
                }
                let _ = reply.send(conn.and_then(f));
            }))'''
b='''            .send(Box::new({
                let queued = std::time::Instant::now();
                let name = std::any::type_name::<F>();
                move |conn: Result<&mut Connection>| {
                if skip_if_left && job_left.load(Ordering::Relaxed) {
                    return;
                }
                let start = std::time::Instant::now();
                let _ = reply.send(conn.and_then(f));
                if std::env::var_os("NGT_PROBE_JOBS").is_some() {
                    eprintln!("PROBEJOB\\t{}\\t{}\\t{}\\t{}", if skip_if_left {"r"} else {"w"}, name, (start - queued).as_micros(), start.elapsed().as_micros());
                }
            }}))'''
assert a in s
open(p,"w").write(s.replace(a,b))
