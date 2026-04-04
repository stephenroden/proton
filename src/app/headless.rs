use crate::app::capture::{
    apply_trace_window, capture_frame_state, capture_frame_state_pixels, frame_dump_path,
    write_rgba_png,
};
use crate::app::cli::DebugOpts;
use crate::audio;
use crate::machine::Bbc;
use crate::renderer;
use anyhow::{Context, Result};
use std::fs::File;
use std::io::{BufWriter, Write};

pub fn run_headless(bbc: &mut Bbc, opts: &DebugOpts) -> Result<()> {
    let trace_window_enabled = opts.trace_start.is_some()
        || opts.trace_end.is_some()
        || !opts.trace_writes.is_empty()
        || !opts.trace_reads.is_empty()
        || !opts.trace_pc.is_empty();
    if opts.dump_audio.is_some() {
        bbc.sound.set_sample_rate(48_000);
        bbc.tape.set_sample_rate(48_000);
    }
    let mut audio_dump = match &opts.dump_audio {
        Some(path) => Some(audio::AudioDump::create(path, 48_000)?),
        None => None,
    };

    if !opts.inject.is_empty() || !opts.inject_raw.is_empty() {
        let mut boot_done: u64 = 0;
        while boot_done < opts.boot_cycles {
            let taken = bbc.step() as u64;
            boot_done += taken;
            if let Some(dump) = audio_dump.as_mut() {
                dump.append_samples(&bbc.take_audio_samples())?;
            }
        }
        for cmd in &opts.inject {
            eprintln!("INJECT: {:?}", cmd);
            bbc.inject_command(cmd);
        }
        for raw in &opts.inject_raw {
            eprintln!("INJECT_RAW: {:?}", raw);
            bbc.inject_raw_bytes(raw.as_bytes());
        }
    }

    apply_trace_window(bbc, opts, 0);

    let mut video_trace = match &opts.dump_video_trace {
        Some(path) => {
            let file = File::create(path)
                .with_context(|| format!("Failed to create video trace '{}'", path.display()))?;
            let mut writer = BufWriter::new(file);
            writeln!(
                writer,
                "frame,cpu_cycles,pc,start_ula,end_ula,start_scr,end_scr,hdisp,vdisp,scanlines,events,crtc_addr,crtc_data,ula_ctrl,ula_palette,sysvia_ifr,sysvia_ier,sysvia_t1,sysvia_t2,sysvia_irq,uservia_ifr,uservia_ier,uservia_t1,uservia_t2,uservia_irq"
            )?;
            Some(writer)
        }
        None => None,
    };

    let mut cycles_run: u64 = 0;
    let mut scheduled_inject = opts.inject_at.clone();
    let mut scheduled_inject_raw = opts.inject_raw_at.clone();
    let mut scheduled_key_press = opts.press_key_at.clone();
    let mut scheduled_hard_break = opts.hard_break_at.clone();
    scheduled_inject.sort_by_key(|(cycles, _)| *cycles);
    scheduled_inject_raw.sort_by_key(|(cycles, _)| *cycles);
    scheduled_key_press.sort_by_key(|press| press.cycle);
    scheduled_hard_break.sort_unstable();
    let mut inject_idx = 0usize;
    let mut inject_raw_idx = 0usize;
    let mut key_press_idx = 0usize;
    let mut hard_break_idx = 0usize;
    let mut key_release_events: Vec<(u64, u8, u8, String)> = Vec::new();

    if video_trace.is_some() || opts.dump_frame_prefix.is_some() {
        let mut frame_index = 0u32;
        let mut blink_on = true;

        while cycles_run < opts.cycles {
            if trace_window_enabled {
                apply_trace_window(bbc, opts, cycles_run);
            }
            let capture = capture_frame_state(bbc, blink_on);
            cycles_run += capture.cycles as u64;
            while inject_idx < scheduled_inject.len()
                && scheduled_inject[inject_idx].0 <= cycles_run
            {
                let (_, cmd) = &scheduled_inject[inject_idx];
                eprintln!("INJECT_AT {}: {:?}", scheduled_inject[inject_idx].0, cmd);
                bbc.inject_command(cmd);
                inject_idx += 1;
            }
            while inject_raw_idx < scheduled_inject_raw.len()
                && scheduled_inject_raw[inject_raw_idx].0 <= cycles_run
            {
                let (_, raw) = &scheduled_inject_raw[inject_raw_idx];
                eprintln!(
                    "INJECT_RAW_AT {}: {:?}",
                    scheduled_inject_raw[inject_raw_idx].0, raw
                );
                bbc.inject_raw_bytes(raw.as_bytes());
                inject_raw_idx += 1;
            }
            while hard_break_idx < scheduled_hard_break.len()
                && scheduled_hard_break[hard_break_idx] <= cycles_run
            {
                let cycle = scheduled_hard_break[hard_break_idx];
                eprintln!("HARD_BREAK_AT {}", cycle);
                bbc.reset();
                hard_break_idx += 1;
            }
            while key_press_idx < scheduled_key_press.len()
                && scheduled_key_press[key_press_idx].cycle <= cycles_run
            {
                let press = &scheduled_key_press[key_press_idx];
                eprintln!("PRESS_KEY_AT {}: {}", press.cycle, press.name);
                bbc.keys.set_key(press.row, press.col, true);
                bbc.sheila.sys_via.keyboard_state_changed(&bbc.keys);
                key_release_events.push((
                    press.cycle.saturating_add(press.duration),
                    press.row,
                    press.col,
                    press.name.clone(),
                ));
                key_press_idx += 1;
            }
            let mut release_idx = 0usize;
            while release_idx < key_release_events.len() {
                let (release_cycle, row, col, name) = &key_release_events[release_idx];
                if *release_cycle <= cycles_run {
                    eprintln!("RELEASE_KEY_AT {}: {}", release_cycle, name);
                    bbc.keys.set_key(*row, *col, false);
                    bbc.sheila.sys_via.keyboard_state_changed(&bbc.keys);
                    key_release_events.swap_remove(release_idx);
                } else {
                    release_idx += 1;
                }
            }

            if let Some(prefix) = &opts.dump_frame_prefix {
                let path = frame_dump_path(prefix, frame_index);
                write_rgba_png(
                    &path,
                    renderer::SCREEN_WIDTH as u32,
                    renderer::SCREEN_HEIGHT as u32,
                    &capture.pixels,
                )?;
            }

            if let Some(writer) = video_trace.as_mut() {
                let mut crtc_addr = 0usize;
                let mut crtc_data = 0usize;
                let mut ula_ctrl = 0usize;
                let mut ula_palette = 0usize;
                for event in &capture.events {
                    match event.kind {
                        renderer::VideoEventKind::CrtcAddress => crtc_addr += 1,
                        renderer::VideoEventKind::CrtcData => crtc_data += 1,
                        renderer::VideoEventKind::UlaControl => ula_ctrl += 1,
                        renderer::VideoEventKind::UlaPalette => ula_palette += 1,
                        renderer::VideoEventKind::Ic32 => {}
                        renderer::VideoEventKind::UserViaT1Write => {}
                        renderer::VideoEventKind::UserViaT1Timeout => {}
                        renderer::VideoEventKind::RamWrite => {}
                    }
                }
                writeln!(
                    writer,
                    "{},{},{:04X},{:02X},{:02X},{:04X},{:04X},{},{},{},{},{},{},{},{},{:02X},{:02X},{},{},{},{:02X},{:02X},{},{},{}",
                    frame_index,
                    capture.cpu_cycles,
                    capture.pc,
                    capture.start_ula.control,
                    capture.end_ula.control,
                    capture.start_crtc.screen_start(),
                    capture.end_crtc.screen_start(),
                    capture.end_crtc.h_displayed(),
                    capture.end_crtc.v_displayed(),
                    capture.end_crtc.scanlines_per_row(),
                    capture.events.len(),
                    crtc_addr,
                    crtc_data,
                    ula_ctrl,
                    ula_palette,
                    capture.sysvia_ifr,
                    capture.sysvia_ier,
                    capture.sysvia_t1,
                    capture.sysvia_t2,
                    if capture.sysvia_irq { 1 } else { 0 },
                    capture.uservia_ifr,
                    capture.uservia_ier,
                    capture.uservia_t1,
                    capture.uservia_t2,
                    if capture.uservia_irq { 1 } else { 0 },
                )?;
            }

            frame_index += 1;
            if frame_index % 25 == 0 {
                blink_on = !blink_on;
            }
        }

        if let Some(mut writer) = video_trace {
            writer.flush()?;
        }
    } else {
        loop {
            if cycles_run >= opts.cycles {
                break;
            }

            if trace_window_enabled {
                apply_trace_window(bbc, opts, cycles_run);
            }

            let pc = bbc.cpu.pc;
            if opts.break_at.contains(&pc) {
                println!(
                    "BREAK pc={:04X} A={:02X} X={:02X} Y={:02X} P={:02X} SP={:02X} cy={}",
                    pc, bbc.cpu.a, bbc.cpu.x, bbc.cpu.y, bbc.cpu.p, bbc.cpu.sp, bbc.cpu.cycles
                );
                dump_mem(bbc, opts);
                return Ok(());
            }

            let taken = bbc.step() as u64;
            cycles_run += taken;
            while inject_idx < scheduled_inject.len()
                && scheduled_inject[inject_idx].0 <= cycles_run
            {
                let (_, cmd) = &scheduled_inject[inject_idx];
                eprintln!("INJECT_AT {}: {:?}", scheduled_inject[inject_idx].0, cmd);
                bbc.inject_command(cmd);
                inject_idx += 1;
            }
            while inject_raw_idx < scheduled_inject_raw.len()
                && scheduled_inject_raw[inject_raw_idx].0 <= cycles_run
            {
                let (_, raw) = &scheduled_inject_raw[inject_raw_idx];
                eprintln!(
                    "INJECT_RAW_AT {}: {:?}",
                    scheduled_inject_raw[inject_raw_idx].0, raw
                );
                bbc.inject_raw_bytes(raw.as_bytes());
                inject_raw_idx += 1;
            }
            while hard_break_idx < scheduled_hard_break.len()
                && scheduled_hard_break[hard_break_idx] <= cycles_run
            {
                let cycle = scheduled_hard_break[hard_break_idx];
                eprintln!("HARD_BREAK_AT {}", cycle);
                bbc.reset();
                hard_break_idx += 1;
            }
            while key_press_idx < scheduled_key_press.len()
                && scheduled_key_press[key_press_idx].cycle <= cycles_run
            {
                let press = &scheduled_key_press[key_press_idx];
                eprintln!("PRESS_KEY_AT {}: {}", press.cycle, press.name);
                bbc.keys.set_key(press.row, press.col, true);
                bbc.sheila.sys_via.keyboard_state_changed(&bbc.keys);
                key_release_events.push((
                    press.cycle.saturating_add(press.duration),
                    press.row,
                    press.col,
                    press.name.clone(),
                ));
                key_press_idx += 1;
            }
            let mut release_idx = 0usize;
            while release_idx < key_release_events.len() {
                let (release_cycle, row, col, name) = &key_release_events[release_idx];
                if *release_cycle <= cycles_run {
                    eprintln!("RELEASE_KEY_AT {}: {}", release_cycle, name);
                    bbc.keys.set_key(*row, *col, false);
                    bbc.sheila.sys_via.keyboard_state_changed(&bbc.keys);
                    key_release_events.swap_remove(release_idx);
                } else {
                    release_idx += 1;
                }
            }
            if let Some(dump) = audio_dump.as_mut() {
                dump.append_samples(&bbc.take_audio_samples())?;
            }
        }
    }

    println!(
        "DONE cy={} pc={:04X} A={:02X} X={:02X} Y={:02X} P={:02X} SP={:02X}",
        bbc.cpu.cycles, bbc.cpu.pc, bbc.cpu.a, bbc.cpu.x, bbc.cpu.y, bbc.cpu.p, bbc.cpu.sp
    );
    if let Some(path) = &opts.dump_frame {
        let pixels = capture_frame_state_pixels(bbc, true);
        write_rgba_png(
            path,
            renderer::SCREEN_WIDTH as u32,
            renderer::SCREEN_HEIGHT as u32,
            &pixels,
        )?;
    }
    dump_mem(bbc, opts);
    if let Some(mut dump) = audio_dump {
        dump.append_samples(&bbc.take_audio_samples())?;
        dump.finalize()?;
    }
    Ok(())
}

fn dump_mem(bbc: &Bbc, opts: &DebugOpts) {
    for &(base, len) in &opts.dump_mem {
        print!("MEM {:04X}:", base);
        for i in 0..len {
            if i % 16 == 0 {
                println!();
                print!("  {:04X}:", base + i);
            }
            print!(" {:02X}", bbc.peek_byte(base + i));
        }
        println!();
    }
}
