//! Headless diagnostic CLI for LumaView (`info`, `scan`, `bench`, `render-preview`).
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]

use clap::{Parser, Subcommand};
use lumaview_catalog::scan_directory;
use lumaview_cms::{DisplayColorSpace, probe_wayland_color_management};
use lumaview_codecs::load_image_file;
use std::fs::File;
use std::io::BufWriter;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

#[derive(Parser)]
#[command(
    name = "lumaview-cli",
    version,
    about = "Headless diagnostics for LumaView"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect format, dimensions, bit depth, EXIF, and embedded color profile of an image.
    Info { file: PathBuf },
    /// Scan a directory for supported non-RAW images (naturally sorted).
    Scan { dir: PathBuf },
    /// Benchmark cold decode + 16-bit liblcms2 display transformation.
    Bench {
        path: PathBuf,
        #[arg(long, default_value = "p3")]
        display: String,
    },
    /// Render a color-managed 16-bit PNG preview targeting the specified display space.
    RenderPreview {
        input: PathBuf,
        output: PathBuf,
        #[arg(long, default_value = "srgb")]
        display: String,
    },
    /// Print Wayland `wp_color_manager_v1` diagnostics.
    Wayland,
}

fn parse_display(name: &str) -> Result<DisplayColorSpace, String> {
    DisplayColorSpace::parse(name).ok_or_else(|| {
        format!("unknown display space '{name}' (expected srgb, p3, adobergb, or rec2020)")
    })
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Info { file } => match load_image_file(&file) {
            Ok(img) => {
                println!("File:        {}", file.display());
                println!("Format:      {}", img.format.name());
                println!("Dimensions:  {} x {}", img.width(), img.height());
                println!("Bit depth:   {} bit/ch", img.bit_depth_per_channel);
                println!("Alpha:       {}", if img.has_alpha { "yes" } else { "no" });
                println!("Orientation: {}", img.exif_orientation);
                println!("Profile:     {}", img.profile_name);
                if let Some(cam) = img.camera_model {
                    println!("Camera:      {cam}");
                }
                if let Some(exp) = img.exposure_info {
                    println!("Exposure:    {exp}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Error: {e}");
                ExitCode::FAILURE
            }
        },
        Command::Scan { dir } => {
            let t0 = Instant::now();
            match scan_directory(&dir) {
                Ok(entries) => {
                    let ms = t0.elapsed().as_secs_f64() * 1000.0;
                    println!(
                        "Found {} supported non-RAW images in {:.2} ms:",
                        entries.len(),
                        ms
                    );
                    for entry in entries {
                        println!("  {}", entry.file_name);
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("Error scanning '{}': {e}", dir.display());
                    ExitCode::FAILURE
                }
            }
        }
        Command::Bench { path, display } => {
            let space = match parse_display(&display) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            };
            let files: Vec<PathBuf> = if path.is_dir() {
                match scan_directory(&path) {
                    Ok(v) => v.into_iter().map(|e| e.path).collect(),
                    Err(e) => {
                        eprintln!("Error: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                vec![path]
            };
            let mut ok_count = 0usize;
            for f in files {
                let t0 = Instant::now();
                let img = match load_image_file(&f) {
                    Ok(i) => i,
                    Err(e) => {
                        eprintln!("SKIP {}: {e}", f.display());
                        continue;
                    }
                };
                let t_decode = t0.elapsed().as_secs_f64() * 1000.0;
                let fmt_name = img.format.name();
                let bit_depth = img.bit_depth_per_channel;
                let t1 = Instant::now();
                let disp = img.into_display_rgba16(space);
                let t_cms = t1.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "{}: {} {}x{} ({}b) | decode={:.2} ms | cms({})={:.2} ms | total={:.2} ms",
                    f.file_name().map_or_else(
                        || f.display().to_string(),
                        |n| n.to_string_lossy().to_string()
                    ),
                    fmt_name,
                    disp.width,
                    disp.height,
                    bit_depth,
                    t_decode,
                    space.name(),
                    t_cms,
                    t_decode + t_cms
                );
                ok_count += 1;
            }
            if ok_count == 0 {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
        Command::RenderPreview {
            input,
            output,
            display,
        } => {
            let space = match parse_display(&display) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            };
            let img = match load_image_file(&input) {
                Ok(i) => i,
                Err(e) => {
                    eprintln!("Error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let disp = img.into_display_rgba16(space);
            let file = match File::create(&output) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("Error creating '{}': {e}", output.display());
                    return ExitCode::FAILURE;
                }
            };
            let mut encoder = png::Encoder::new(BufWriter::new(file), disp.width, disp.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Sixteen);
            let mut writer = match encoder.write_header() {
                Ok(w) => w,
                Err(e) => {
                    eprintln!("PNG header error: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let mut be_bytes = Vec::with_capacity(disp.data.len() * 2);
            for &sample in &disp.data {
                be_bytes.extend_from_slice(&sample.to_be_bytes());
            }
            if let Err(e) = writer.write_image_data(&be_bytes) {
                eprintln!("PNG write error: {e}");
                return ExitCode::FAILURE;
            }
            println!(
                "Rendered {} -> {} ({}x{}, 16-bit RGBA, target={})",
                input.display(),
                output.display(),
                disp.width,
                disp.height,
                space.name()
            );
            ExitCode::SUCCESS
        }
        Command::Wayland => {
            let d = probe_wayland_color_management();
            println!("Wayland session:      {}", d.is_wayland);
            println!("wp_color_manager_v1:  {}", d.protocol_supported);
            println!("Parametric profiles:  {}", d.parametric_supported);
            println!("ICC v2/v4 support:    {}", d.icc_v2_v4_supported);
            println!("Display P3 support:   {}", d.supports_display_p3);
            println!("Adobe RGB support:    {}", d.supports_adobe_rgb);
            println!("BT.2020 support:      {}", d.supports_bt2020);
            println!("Outputs detected:     {}", d.output_count);
            println!("Wide-gamut output:    {}", d.any_wide_gamut_output);
            println!("Monitor ICC profile:  {}", d.has_icc_output_profile);
            println!("Detected gamut:       {}", d.detected_gamut.name());
            println!("Recommended (10/16b): {}", d.recommended_space.name());
            println!("Recommended (8b):     {}", d.recommended_space_8bit.name());
            ExitCode::SUCCESS
        }
    }
}
