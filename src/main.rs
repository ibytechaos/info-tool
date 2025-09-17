use clap::{Parser, Subcommand};
use std::sync::OnceLock;

#[derive(Parser)]
#[command(name = "info")]
#[command(about = "A simple system information tool for zellij status bar")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Display CPU usage percentage
    Cpu,
    /// Display memory usage percentage
    Mem,
}

#[cfg(target_os = "macos")]
fn get_cpu_usage() -> Result<f32, Box<dyn std::error::Error>> {
    use std::mem;
    
    #[repr(C)]
    struct HostCpuLoadInfo {
        cpu_ticks: [u32; 4], // CPU_STATE_USER, CPU_STATE_SYSTEM, CPU_STATE_IDLE, CPU_STATE_NICE
    }
    
    unsafe extern "C" {
        fn host_statistics(
            host_port: u32,
            flavor: i32,
            host_info: *mut HostCpuLoadInfo,
            host_info_cnt: *mut u32,
        ) -> i32;
        fn mach_host_self() -> u32;
    }
    
    const HOST_CPU_LOAD_INFO: i32 = 3;
    
    let mut cpu_info = HostCpuLoadInfo { cpu_ticks: [0; 4] };
    let mut info_count = (mem::size_of::<HostCpuLoadInfo>() / mem::size_of::<u32>()) as u32;
    
    unsafe {
        let result = host_statistics(
            mach_host_self(),
            HOST_CPU_LOAD_INFO,
            &mut cpu_info as *mut _ as *mut HostCpuLoadInfo,
            &mut info_count,
        );
        
        if result == 0 {
            let user = cpu_info.cpu_ticks[0] as u64;
            let system = cpu_info.cpu_ticks[1] as u64;
            let idle = cpu_info.cpu_ticks[2] as u64;
            let nice = cpu_info.cpu_ticks[3] as u64;
            
            let total = user + system + idle + nice;
            if total > 0 {
                let used = total - idle;
                return Ok((used as f32 / total as f32) * 100.0);
            }
        }
    }
    
    Ok(0.0)
}

#[cfg(target_os = "linux")]
fn get_cpu_usage() -> Result<f32, Box<dyn std::error::Error>> {
    use std::fs;
    
    let content = fs::read_to_string("/proc/stat")?;
    let first_line = content.lines().next().unwrap_or("");
    
    if first_line.starts_with("cpu ") {
        let values: Vec<u64> = first_line
            .split_whitespace()
            .skip(1)
            .take(7)
            .map(|s| s.parse().unwrap_or(0))
            .collect();
        
        if values.len() >= 4 {
            let idle = values[3];
            let total: u64 = values.iter().sum();
            
            if total > 0 {
                return Ok(((total - idle) as f32 / total as f32) * 100.0);
            }
        }
    }
    
    Ok(0.0)
}

// 缓存总内存大小，避免重复调用system_profiler
static TOTAL_MEMORY_GB: OnceLock<f32> = OnceLock::new();

#[cfg(target_os = "macos")]
fn get_total_memory_gb() -> f32 {
    *TOTAL_MEMORY_GB.get_or_init(|| {
        use std::process::Command;
        
        // 使用sysctl更快地获取总内存
        if let Ok(output) = Command::new("sysctl")
            .args(&["-n", "hw.memsize"])
            .output() {
            if let Ok(bytes_str) = String::from_utf8(output.stdout) {
                if let Ok(bytes) = bytes_str.trim().parse::<u64>() {
                    return bytes as f32 / (1024.0 * 1024.0 * 1024.0);
                }
            }
        }
        
        // 备用方案：使用system_profiler
        if let Ok(output) = Command::new("system_profiler")
            .arg("SPHardwareDataType")
            .output() {
            let output_str = String::from_utf8_lossy(&output.stdout);
            for line in output_str.lines() {
                if line.contains("Memory:") {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    for i in 0..parts.len() {
                        if parts[i] == "Memory:" && i + 1 < parts.len() {
                            return parts[i + 1].parse().unwrap_or(128.0);
                        }
                    }
                }
            }
        }
        
        128.0 // 默认值
    })
}

#[cfg(target_os = "macos")]
fn get_memory_usage() -> Result<f32, Box<dyn std::error::Error>> {
    use std::process::Command;
    
    let total_gb = get_total_memory_gb();
    
    // 获取vm_stat信息
    let output = Command::new("vm_stat").output()?;
    let output_str = String::from_utf8_lossy(&output.stdout);
    
    let mut page_size = 16384u64; // 默认16KB
    let mut active_pages = 0u64;
    let mut wired_pages = 0u64;
    let mut compressed_pages = 0u64;
    
    for line in output_str.lines() {
        if line.starts_with("page size of") {
            // 解析 "page size of 16384 bytes"
            if let Some(size_str) = line.split_whitespace().nth(3) {
                page_size = size_str.parse().unwrap_or(16384);
            }
        } else if line.starts_with("Pages active:") {
            if let Some(pages_str) = line.split_whitespace().nth(2) {
                active_pages = pages_str.trim_end_matches('.').parse().unwrap_or(0);
            }
        } else if line.starts_with("Pages wired down:") {
            if let Some(pages_str) = line.split_whitespace().nth(3) {
                wired_pages = pages_str.trim_end_matches('.').parse().unwrap_or(0);
            }
        } else if line.starts_with("Pages occupied by compressor:") {
            if let Some(pages_str) = line.split_whitespace().nth(4) {
                compressed_pages = pages_str.trim_end_matches('.').parse().unwrap_or(0);
            }
        }
    }
    
    // 计算使用的内存：active + wired + compressed
    let used_pages = active_pages + wired_pages + compressed_pages;
    let used_gb = (used_pages * page_size) as f64 / (1024.0 * 1024.0 * 1024.0);
    let usage_percent = (used_gb / total_gb as f64) * 100.0;
    
    Ok(usage_percent as f32)
}

#[cfg(target_os = "linux")]
fn get_memory_usage() -> Result<f32, Box<dyn std::error::Error>> {
    use std::fs;
    
    let content = fs::read_to_string("/proc/meminfo")?;
    let mut total = 0u64;
    let mut available = 0u64;
    
    for line in content.lines() {
        if line.starts_with("MemTotal:") {
            total = line.split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0);
        } else if line.starts_with("MemAvailable:") {
            available = line.split_whitespace().nth(1).unwrap_or("0").parse().unwrap_or(0);
        }
    }
    
    if total > 0 {
        let used = total - available;
        return Ok((used as f32 / total as f32) * 100.0);
    }
    
    Ok(0.0)
}

fn main() {
    let cli = Cli::parse();

    match cli.command {
        Commands::Cpu => {
            match get_cpu_usage() {
                Ok(cpu_usage) => println!("{}%", cpu_usage.round() as u32),
                Err(_) => println!("0%"),
            }
        },
        Commands::Mem => {
            match get_memory_usage() {
                Ok(mem_usage) => println!("{}%", mem_usage.round() as u32),
                Err(_) => println!("0%"),
            }
        },
    }
}