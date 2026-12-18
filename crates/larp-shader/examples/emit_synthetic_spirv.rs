// SPDX-License-Identifier: GPL-3.0-or-later
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os().nth(1).ok_or("output path required")?;
    let words = if std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("memory")) {
        larp_shader::spirv::translate_memory_compute(&larp_shader::spirv::memory_fixture())?
    } else if std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("vector")) {
        larp_shader::spirv::translate_dynamic_compute(&larp_shader::spirv::dynamic_fixture())?
    } else if std::env::args_os().nth(2).is_some() {
        larp_shader::spirv::translate_scalar_compute(&larp_shader::spirv::scalar_fixture())?
    } else {
        larp_shader::spirv::translate_empty_compute(&0xBF81_0000u32.to_le_bytes())?
    };
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
    std::fs::write(path, bytes)?;
    Ok(())
}
