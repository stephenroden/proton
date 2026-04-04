use anyhow::{Context, Result};
use std::path::PathBuf;

#[derive(Clone)]
pub struct DebugOpts {
    pub headless: bool,
    pub cycles: u64,
    pub boot_cycles: u64,
    pub dump_audio: Option<PathBuf>,
    pub dump_frame: Option<PathBuf>,
    pub dump_frame_prefix: Option<PathBuf>,
    pub dump_video_trace: Option<PathBuf>,
    pub disc_path: Option<PathBuf>,
    pub inject: Vec<String>,
    pub inject_raw: Vec<String>,
    pub inject_at: Vec<(u64, String)>,
    pub inject_raw_at: Vec<(u64, String)>,
    pub press_key_at: Vec<ScheduledKeyPress>,
    pub hard_break_at: Vec<u64>,
    pub trace_writes: Vec<(u16, u16)>,
    pub trace_reads: Vec<(u16, u16)>,
    pub trace_pc: Vec<(u16, u16)>,
    pub trace_start: Option<u64>,
    pub trace_end: Option<u64>,
    pub trace_exec_trigger_pc: Option<u16>,
    pub trace_exec_cycles: Option<u64>,
    pub break_at: Vec<u16>,
    pub dump_mem: Vec<(u16, u16)>,
    pub no_dfs: bool,
    pub no_disc: bool,
    pub tape_path: Option<PathBuf>,
}

impl DebugOpts {
    fn new() -> Self {
        Self {
            headless: false,
            cycles: 2_000_000,
            boot_cycles: 4_000_000,
            dump_audio: None,
            dump_frame: None,
            dump_frame_prefix: None,
            dump_video_trace: None,
            disc_path: None,
            inject: Vec::new(),
            inject_raw: Vec::new(),
            inject_at: Vec::new(),
            inject_raw_at: Vec::new(),
            press_key_at: Vec::new(),
            hard_break_at: Vec::new(),
            trace_writes: Vec::new(),
            trace_reads: Vec::new(),
            trace_pc: Vec::new(),
            trace_start: None,
            trace_end: None,
            trace_exec_trigger_pc: None,
            trace_exec_cycles: None,
            break_at: Vec::new(),
            dump_mem: Vec::new(),
            no_dfs: false,
            no_disc: false,
            tape_path: None,
        }
    }
}

#[derive(Clone)]
pub struct ScheduledKeyPress {
    pub cycle: u64,
    pub row: u8,
    pub col: u8,
    pub duration: u64,
    pub name: String,
}

/// Parse ADDR:LEN from hex string, e.g. "7C00:400" -> (0x7C00, 0x400)
fn parse_range(s: &str) -> Result<(u16, u16)> {
    let (addr_s, len_s) = s
        .split_once(':')
        .ok_or_else(|| anyhow::anyhow!("expected ADDR:LEN, got '{}'", s))?;
    let addr = u16::from_str_radix(addr_s.trim_start_matches("0x"), 16)
        .map_err(|e| anyhow::anyhow!("bad addr '{}': {}", addr_s, e))?;
    let len = u16::from_str_radix(len_s.trim_start_matches("0x"), 16)
        .map_err(|e| anyhow::anyhow!("bad len '{}': {}", len_s, e))?;
    Ok((addr, len))
}

/// Parse a hex address, e.g. "BEC8" -> 0xBEC8
fn parse_addr(s: &str) -> Result<u16> {
    u16::from_str_radix(s.trim_start_matches("0x"), 16)
        .map_err(|e| anyhow::anyhow!("bad addr '{}': {}", s, e))
}

fn parse_injected_at(s: &str) -> Result<(u64, String)> {
    let (cycles_s, payload) = s
        .split_once(':')
        .ok_or_else(|| anyhow::anyhow!("expected CYCLES:TEXT, got '{}'", s))?;
    let cycles = cycles_s
        .parse::<u64>()
        .context("CYCLES in scheduled injection must be an integer")?;
    Ok((cycles, payload.to_string()))
}

fn parse_key_name(name: &str) -> Result<(u8, u8)> {
    match name.trim().to_ascii_uppercase().as_str() {
        "SPACE" | "SPC" => Ok((6, 2)),
        "RETURN" | "RET" | "ENTER" => Ok((4, 9)),
        "SHIFT" => Ok((0, 0)),
        "TAB" => Ok((6, 0)),
        "0" => Ok((2, 7)),
        "1" => Ok((3, 0)),
        "2" => Ok((3, 1)),
        "3" => Ok((1, 1)),
        "4" => Ok((1, 2)),
        "5" => Ok((1, 3)),
        "6" => Ok((3, 4)),
        "7" => Ok((4, 2)),
        "8" => Ok((5, 1)),
        "9" => Ok((2, 6)),
        "A" => Ok((4, 1)),
        "Z" => Ok((6, 1)),
        _ => Err(anyhow::anyhow!("unsupported key '{}'", name)),
    }
}

fn parse_scheduled_key_press(s: &str) -> Result<ScheduledKeyPress> {
    let mut parts = s.split(':');
    let cycle = parts
        .next()
        .ok_or_else(|| anyhow::anyhow!("expected CYCLES:KEY[:DURATION], got '{}'", s))?
        .parse::<u64>()
        .context("CYCLES in scheduled key press must be an integer")?;
    let name = parts
        .next()
        .ok_or_else(|| anyhow::anyhow!("expected CYCLES:KEY[:DURATION], got '{}'", s))?
        .to_string();
    let duration = match parts.next() {
        Some(v) => v
            .parse::<u64>()
            .context("DURATION in scheduled key press must be an integer")?,
        None => 100_000,
    };
    if parts.next().is_some() {
        return Err(anyhow::anyhow!(
            "expected CYCLES:KEY[:DURATION], got '{}'",
            s
        ));
    }
    let (row, col) = parse_key_name(&name)?;
    Ok(ScheduledKeyPress {
        cycle,
        row,
        col,
        duration,
        name,
    })
}

pub fn parse_args() -> Result<DebugOpts> {
    let mut opts = DebugOpts::new();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--headless" => {
                opts.headless = true;
            }
            "--no-dfs" => {
                opts.no_dfs = true;
            }
            "--no-disc" => {
                opts.no_disc = true;
            }
            "--boot-cycles" => {
                i += 1;
                opts.boot_cycles = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--boot-cycles requires a value"))?
                    .parse::<u64>()
                    .context("--boot-cycles value must be an integer")?;
            }
            "--inject" => {
                i += 1;
                let s = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--inject requires a command string"))?;
                opts.inject.push(s.clone());
            }
            "--inject-raw" => {
                i += 1;
                let s = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--inject-raw requires a string"))?;
                opts.inject_raw.push(s.clone());
            }
            "--inject-at" => {
                i += 1;
                let s = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--inject-at requires CYCLES:TEXT"))?;
                opts.inject_at.push(parse_injected_at(s)?);
            }
            "--inject-raw-at" => {
                i += 1;
                let s = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--inject-raw-at requires CYCLES:TEXT"))?;
                opts.inject_raw_at.push(parse_injected_at(s)?);
            }
            "--press-key-at" => {
                i += 1;
                let s = args.get(i).ok_or_else(|| {
                    anyhow::anyhow!("--press-key-at requires CYCLES:KEY[:DURATION]")
                })?;
                opts.press_key_at.push(parse_scheduled_key_press(s)?);
            }
            "--hard-break-at" => {
                i += 1;
                let cycle = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--hard-break-at requires CYCLES"))?
                    .parse::<u64>()
                    .context("--hard-break-at value must be an integer")?;
                opts.hard_break_at.push(cycle);
            }
            "--dump-audio" => {
                i += 1;
                let path = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--dump-audio requires a path"))?;
                opts.dump_audio = Some(PathBuf::from(path));
            }
            "--dump-frame" => {
                i += 1;
                let path = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--dump-frame requires a path"))?;
                opts.dump_frame = Some(PathBuf::from(path));
            }
            "--dump-frame-prefix" => {
                i += 1;
                let path = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--dump-frame-prefix requires a path prefix"))?;
                opts.dump_frame_prefix = Some(PathBuf::from(path));
            }
            "--dump-video-trace" => {
                i += 1;
                let path = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--dump-video-trace requires a path"))?;
                opts.dump_video_trace = Some(PathBuf::from(path));
            }
            "--disc" => {
                i += 1;
                let path = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--disc requires a path"))?;
                opts.disc_path = Some(PathBuf::from(path));
            }
            "--tape" => {
                i += 1;
                let path = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--tape requires a path"))?;
                opts.tape_path = Some(PathBuf::from(path));
            }
            "--cycles" => {
                i += 1;
                opts.cycles = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--cycles requires a value"))?
                    .parse::<u64>()
                    .context("--cycles value must be an integer")?;
            }
            "--trace-writes" => {
                i += 1;
                let s = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--trace-writes requires ADDR:LEN"))?;
                opts.trace_writes.push(parse_range(s)?);
            }
            "--trace-reads" => {
                i += 1;
                let s = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--trace-reads requires ADDR:LEN"))?;
                opts.trace_reads.push(parse_range(s)?);
            }
            "--trace-pc" => {
                i += 1;
                let s = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--trace-pc requires ADDR:LEN"))?;
                opts.trace_pc.push(parse_range(s)?);
            }
            "--trace-start" => {
                i += 1;
                opts.trace_start = Some(
                    args.get(i)
                        .ok_or_else(|| anyhow::anyhow!("--trace-start requires a value"))?
                        .parse::<u64>()
                        .context("--trace-start value must be an integer")?,
                );
            }
            "--trace-end" => {
                i += 1;
                opts.trace_end = Some(
                    args.get(i)
                        .ok_or_else(|| anyhow::anyhow!("--trace-end requires a value"))?
                        .parse::<u64>()
                        .context("--trace-end value must be an integer")?,
                );
            }
            "--trace-exec-trigger-pc" => {
                i += 1;
                let s = args.get(i).ok_or_else(|| {
                    anyhow::anyhow!("--trace-exec-trigger-pc requires an address")
                })?;
                opts.trace_exec_trigger_pc = Some(parse_addr(s)?);
            }
            "--trace-exec-cycles" => {
                i += 1;
                opts.trace_exec_cycles = Some(
                    args.get(i)
                        .ok_or_else(|| anyhow::anyhow!("--trace-exec-cycles requires a value"))?
                        .parse::<u64>()
                        .context("--trace-exec-cycles value must be an integer")?,
                );
            }
            "--break-at" => {
                i += 1;
                let s = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--break-at requires ADDR"))?;
                opts.break_at.push(parse_addr(s)?);
            }
            "--dump-mem" => {
                i += 1;
                let s = args
                    .get(i)
                    .ok_or_else(|| anyhow::anyhow!("--dump-mem requires ADDR:LEN"))?;
                opts.dump_mem.push(parse_range(s)?);
            }
            other => {
                return Err(anyhow::anyhow!("unknown argument: '{}'", other));
            }
        }
        i += 1;
    }
    Ok(opts)
}
