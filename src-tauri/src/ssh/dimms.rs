use serde::Serialize;

use super::client::SshHandle;
use super::collector::{self, Incomplete, Sections};
use super::SshError;

const COLLECT_SCRIPT: &str = include_str!("dimms.sh");

pub const PRIVILEGED_COMMAND: &str =
    "echo @@dmi; od -An -v -tx1 /sys/firmware/dmi/tables/DMI 2>/dev/null; echo @@end";

const PHYSICAL_MEMORY_ARRAY: u8 = 16;
const MEMORY_DEVICE: u8 = 17;
const END_OF_TABLE: u8 = 127;
const STRUCTURE_HEADER_LENGTH: usize = 4;

const FIRMWARE_PLACEHOLDERS: [&str; 9] = [
    "unknown",
    "not specified",
    "none",
    "n/a",
    "no module installed",
    "not available",
    "to be filled by o.e.m.",
    "empty",
    "default string",
];

#[derive(Debug, Clone, Default, Serialize)]
pub struct MemoryModule {
    pub locator: String,
    pub bank: Option<String>,
    pub kind: String,
    pub size_bytes: u64,
    pub speed_mts: Option<u32>,
    pub configured_mts: Option<u32>,
    pub manufacturer: Option<String>,
    pub part_number: Option<String>,
    pub rank: Option<u8>,
    pub form_factor: Option<String>,
    pub detail: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MemoryInventory {
    pub modules: Vec<MemoryModule>,
    pub total_slots: usize,
    pub empty_slots: usize,
    pub ecc: Option<String>,
    pub max_capacity_bytes: Option<u64>,
    pub source: Option<&'static str>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct RawModules {
    pub edac: Vec<MemoryModule>,
    pub dmi: Vec<u8>,
}

impl RawModules {
    pub fn is_empty(&self) -> bool {
        self.edac.is_empty() && self.dmi.is_empty()
    }
}

pub async fn collect(ssh: &SshHandle) -> Result<RawModules, SshError> {
    let stdout = collector::run_script(ssh, COLLECT_SCRIPT).await?;
    parse(&stdout).map_err(SshError::Collector)
}

pub fn parse(stdout: &str) -> Result<RawModules, String> {
    let sections = Sections::parse(stdout);
    sections.complete().map_err(|incomplete| match incomplete {
        Incomplete::Empty => "the host produced no output; its login shell may run a forced command".to_string(),
        Incomplete::Truncated => "the memory-module read was cut short before it finished".to_string(),
    })?;
    Ok(RawModules { edac: parse_edac(sections.get("edac")), dmi: decode_hex(sections.get("dmi")) })
}

pub fn merge_privileged(raw: &mut RawModules, stdout: &str) -> bool {
    let sections = Sections::parse(stdout);
    if sections.complete().is_err() {
        return false;
    }
    if let Some(text) = sections.opt("dmi") {
        raw.dmi = decode_hex(text);
    }
    true
}

pub fn inventory(raw: &RawModules) -> MemoryInventory {
    let dmi = from_dmi(&raw.dmi);
    if dmi.source.is_some() {
        return dmi;
    }

    let (modules, empty): (Vec<_>, Vec<_>) =
        raw.edac.iter().cloned().partition(|module| module.size_bytes > 0);
    if modules.is_empty() {
        return MemoryInventory::default();
    }
    MemoryInventory {
        total_slots: modules.len() + empty.len(),
        empty_slots: empty.len(),
        modules,
        source: Some("edac"),
        ..Default::default()
    }
}

// Field offsets and codes are from SMBIOS DSP0134, §7.17 (type 16) and §7.18 (type 17).
fn from_dmi(bytes: &[u8]) -> MemoryInventory {
    let mut inventory = MemoryInventory::default();
    if bytes.is_empty() {
        return inventory;
    }

    for structure in structures(bytes) {
        match structure.kind {
            PHYSICAL_MEMORY_ARRAY => {
                if inventory.ecc.is_none() {
                    inventory.ecc = structure.byte(0x06).and_then(error_correction).map(str::to_string);
                }
                // A multi-socket machine has one array per socket, so the capacities add up.
                if let Some(capacity) = max_capacity_bytes(&structure) {
                    *inventory.max_capacity_bytes.get_or_insert(0) += capacity;
                }
            }
            MEMORY_DEVICE => {
                inventory.total_slots += 1;
                match memory_device(&structure) {
                    Some(module) => inventory.modules.push(module),
                    None => inventory.empty_slots += 1,
                }
            }
            _ => {}
        }
    }

    let firmware_listed_slots = inventory.total_slots > 0;
    if firmware_listed_slots {
        inventory.source = Some("dmi");
    }
    inventory
}

fn max_capacity_bytes(array: &Structure) -> Option<u64> {
    const CAPACITY_IN_EXTENDED_FIELD: u32 = 0x8000_0000;
    const CAPACITY_UNKNOWN: u32 = 0xFFFF_FFFF;
    match array.dword(0x07) {
        Some(CAPACITY_IN_EXTENDED_FIELD) | None => array.qword(0x0F),
        Some(0) | Some(CAPACITY_UNKNOWN) => None,
        Some(kilobytes) => Some(u64::from(kilobytes) * 1024),
    }
}

fn memory_device(structure: &Structure) -> Option<MemoryModule> {
    const NO_MODULE_INSTALLED: u16 = 0;
    const SIZE_UNKNOWN: u16 = 0xFFFF;
    const SIZE_IN_EXTENDED_FIELD: u16 = 0x7FFF;
    const SIZE_IN_KILOBYTES_FLAG: u16 = 0x8000;
    let size_bytes = match structure.word(0x0C)? {
        NO_MODULE_INSTALLED => return None,
        SIZE_UNKNOWN => 0,
        SIZE_IN_EXTENDED_FIELD => extended_size_bytes(structure),
        kilobytes if kilobytes & SIZE_IN_KILOBYTES_FLAG != 0 => {
            u64::from(kilobytes & !SIZE_IN_KILOBYTES_FLAG) * 1024
        }
        megabytes => u64::from(megabytes) * 1024 * 1024,
    };

    let detail = structure.word(0x13).map(type_detail).unwrap_or_default();
    Some(MemoryModule {
        locator: structure
            .string(0x10)
            .unwrap_or_else(|| format!("slot {:#06x}", structure.handle())),
        bank: structure.string(0x11),
        kind: structure.byte(0x12).map(memory_type).unwrap_or("Unknown").to_string(),
        size_bytes,
        speed_mts: speed(structure, 0x15, 0x54),
        configured_mts: speed(structure, 0x20, 0x58),
        manufacturer: structure.string(0x17),
        // Serial number (0x18) and asset tag (0x19) are deliberately not read: they identify the machine.
        part_number: structure.string(0x1A),
        rank: rank(structure),
        form_factor: structure.byte(0x0E).and_then(form_factor).map(str::to_string),
        detail,
    })
}

fn extended_size_bytes(structure: &Structure) -> u64 {
    const WITHOUT_RESERVED_TOP_BIT: u32 = 0x7FFF_FFFF;
    let megabytes = structure.dword(0x1C).unwrap_or(0) & WITHOUT_RESERVED_TOP_BIT;
    u64::from(megabytes) * 1024 * 1024
}

fn speed(structure: &Structure, offset: usize, extended_offset: usize) -> Option<u32> {
    const SPEED_IN_EXTENDED_FIELD: u16 = 0xFFFF;
    match structure.word(offset)? {
        0 => None,
        SPEED_IN_EXTENDED_FIELD => structure.dword(extended_offset).filter(|value| *value > 0),
        value => Some(u32::from(value)),
    }
}

fn rank(structure: &Structure) -> Option<u8> {
    const ATTRIBUTES: usize = 0x1B;
    const RANK_BITS: u8 = 0x0F;
    structure.byte(ATTRIBUTES).map(|attributes| attributes & RANK_BITS).filter(|rank| *rank > 0)
}

struct Structure<'a> {
    kind: u8,
    formatted_area: &'a [u8],
    strings: Vec<String>,
}

impl Structure<'_> {
    fn handle(&self) -> u16 {
        self.word(0x02).unwrap_or(0)
    }

    fn byte(&self, offset: usize) -> Option<u8> {
        self.formatted_area.get(offset).copied()
    }

    fn word(&self, offset: usize) -> Option<u16> {
        let bytes = self.formatted_area.get(offset..offset + 2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn dword(&self, offset: usize) -> Option<u32> {
        let bytes = self.formatted_area.get(offset..offset + 4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn qword(&self, offset: usize) -> Option<u64> {
        let bytes = self.formatted_area.get(offset..offset + 8)?;
        Some(u64::from_le_bytes(bytes.try_into().ok()?))
    }

    fn string(&self, offset: usize) -> Option<String> {
        let one_based_index = self.byte(offset)?;
        let value = self.strings.get(usize::from(one_based_index).checked_sub(1)?)?.trim();
        if value.is_empty() || FIRMWARE_PLACEHOLDERS.iter().any(|text| value.eq_ignore_ascii_case(text)) {
            return None;
        }
        Some(value.to_string())
    }
}

// A truncated table yields the structures before the cut, not an error: the memory devices sit early in it.
fn structures(bytes: &[u8]) -> Vec<Structure<'_>> {
    let mut out = Vec::new();
    let mut cursor = 0usize;

    while cursor + STRUCTURE_HEADER_LENGTH <= bytes.len() {
        let kind = bytes[cursor];
        let length = usize::from(bytes[cursor + 1]);
        if length < STRUCTURE_HEADER_LENGTH || cursor + length > bytes.len() {
            break;
        }
        let formatted_area = &bytes[cursor..cursor + length];
        let Some((strings, next_structure)) = string_set(bytes, cursor + length) else {
            return out;
        };

        out.push(Structure { kind, formatted_area, strings });
        if kind == END_OF_TABLE {
            break;
        }
        cursor = next_structure;
    }
    out
}

fn string_set(bytes: &[u8], start: usize) -> Option<(Vec<String>, usize)> {
    let has_no_strings = bytes.get(start) == Some(&0) && bytes.get(start + 1) == Some(&0);
    if has_no_strings {
        return Some((Vec::new(), start + 2));
    }

    let mut strings = Vec::new();
    let mut position = start;
    loop {
        let string_start = position;
        while position < bytes.len() && bytes[position] != 0 {
            position += 1;
        }
        if position >= bytes.len() {
            return None;
        }
        strings.push(String::from_utf8_lossy(&bytes[string_start..position]).into_owned());
        position += 1;
        match bytes.get(position) {
            Some(0) => return Some((strings, position + 1)),
            Some(_) => continue,
            None => return None,
        }
    }
}

// Stops rather than skips: a stray `sudo:` line must not be stitched into a table that parses as plausible nonsense.
fn decode_hex(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    for token in text.split_whitespace() {
        match u8::from_str_radix(token, 16) {
            Ok(byte) if token.len() == 2 => bytes.push(byte),
            _ => break,
        }
    }
    bytes
}

// DSP0134 7.18.2.
fn memory_type(value: u8) -> &'static str {
    match value {
        0x03 => "DRAM",
        0x07 => "RAM",
        0x0F => "SDRAM",
        0x11 => "RDRAM",
        0x12 => "DDR",
        0x13 => "DDR2",
        0x14 => "DDR2 FB-DIMM",
        0x18 => "DDR3",
        0x19 => "FBD2",
        0x1A => "DDR4",
        0x1B => "LPDDR",
        0x1C => "LPDDR2",
        0x1D => "LPDDR3",
        0x1E => "LPDDR4",
        0x1F => "Non-volatile",
        0x20 => "HBM",
        0x21 => "HBM2",
        0x22 => "DDR5",
        0x23 => "LPDDR5",
        0x24 => "HBM3",
        _ => "Unknown",
    }
}

// DSP0134 7.18.1.
fn form_factor(value: u8) -> Option<&'static str> {
    Some(match value {
        0x03 => "SIMM",
        0x05 => "Chip",
        0x09 => "DIMM",
        0x0A => "TSOP",
        0x0B => "Row of chips",
        0x0C => "RIMM",
        0x0D => "SODIMM",
        0x0E => "SRIMM",
        0x0F => "FB-DIMM",
        0x10 => "Die",
        _ => return None,
    })
}

// DSP0134 7.18.3. The lower bits are obsolete DRAM technologies, or `Synchronous`, which every module sets.
fn type_detail(value: u16) -> Vec<String> {
    [(12, "Non-volatile"), (13, "Registered"), (14, "Unbuffered"), (15, "LRDIMM")]
        .into_iter()
        .filter(|(bit, _)| value & (1 << bit) != 0)
        .map(|(_, name)| name.to_string())
        .collect()
}

// DSP0134 7.17.3.
fn error_correction(value: u8) -> Option<&'static str> {
    Some(match value {
        0x03 => "None",
        0x04 => "Parity",
        0x05 => "Single-bit ECC",
        0x06 => "Multi-bit ECC",
        0x07 => "CRC",
        _ => return None,
    })
}

fn parse_edac(text: &str) -> Vec<MemoryModule> {
    let mut modules: Vec<MemoryModule> = Vec::new();

    for line in text.lines() {
        let (key, value) = match line.trim_end().split_once(' ') {
            Some((key, value)) => (key, value.trim()),
            None => continue,
        };
        if key == "slot" {
            let directory_name = value.rsplit('/').next().unwrap_or(value);
            modules.push(MemoryModule {
                locator: directory_name.to_string(),
                kind: "Unknown".into(),
                ..Default::default()
            });
            continue;
        }
        let Some(module) = modules.last_mut() else { continue };
        match key {
            "dimm_label" if !value.is_empty() => module.locator = value.to_string(),
            "dimm_location" if !value.is_empty() => module.bank = Some(value.to_string()),
            "size" => {
                let megabytes = value.parse::<u64>().unwrap_or(0);
                module.size_bytes = megabytes * 1024 * 1024;
            }
            "dimm_mem_type" if !value.is_empty() => match value.split_once('-') {
                Some((buffering, kind)) => {
                    module.kind = kind.to_string();
                    module.detail = vec![buffering.to_string()];
                }
                None => module.kind = value.to_string(),
            },
            _ => {}
        }
    }
    modules
}

#[cfg(test)]
mod tests {
    use super::*;

    // A real SMBIOS 3.6 table in `od -An -v -tx1` form. Serial numbers and asset tags were
    // overwritten with same-length `X`s, so every offset is still the one the firmware wrote.
    const REAL_TABLE: &str = include_str!("testdata/dmi-ddr5.txt");

    fn real_inventory() -> MemoryInventory {
        let raw = parse(&format!("@@edac\n@@dmi\n{REAL_TABLE}@@end\n")).expect("sentinel present");
        inventory(&raw)
    }

    #[test]
    fn reads_four_ddr5_modules_from_a_real_smbios_table() {
        let inventory = real_inventory();
        assert_eq!(inventory.source, Some("dmi"));
        assert_eq!(inventory.total_slots, 4);
        assert_eq!(inventory.empty_slots, 0);
        assert_eq!(inventory.ecc.as_deref(), Some("None"));
        assert_eq!(inventory.max_capacity_bytes, Some(128 * 1024 * 1024 * 1024));

        let first = &inventory.modules[0];
        assert_eq!(first.locator, "Controller0-DIMMA1");
        assert_eq!(first.kind, "DDR5");
        assert_eq!(first.size_bytes, 16 * 1024 * 1024 * 1024);
        assert_eq!(first.speed_mts, Some(5600));
        assert_eq!(first.configured_mts, Some(5600));
        assert_eq!(first.manufacturer.as_deref(), Some("Kingston"));
        assert_eq!(first.part_number.as_deref(), Some("KF564C32-16"));
        assert_eq!(first.rank, Some(1));
        assert_eq!(first.form_factor.as_deref(), Some("DIMM"));
        assert_eq!(first.bank.as_deref(), Some("BANK 0"));
        assert!(first.detail.is_empty(), "{:?}", first.detail);

        let locators: Vec<&str> = inventory.modules.iter().map(|m| m.locator.as_str()).collect();
        assert_eq!(
            locators,
            ["Controller0-DIMMA1", "Controller0-DIMMA2", "Controller1-DIMMB1", "Controller1-DIMMB2"]
        );
    }

    #[test]
    fn serial_numbers_and_asset_tags_never_reach_the_modules() {
        let inventory = real_inventory();
        let rendered = format!("{:?}", inventory.modules);
        assert!(!rendered.contains('X'), "{rendered}");
    }

    fn rebuild(bytes: &[u8], mut edit: impl FnMut(u8, &mut Vec<u8>)) -> Vec<u8> {
        let mut out = Vec::new();
        for structure in structures(bytes) {
            let mut formatted_area = structure.formatted_area.to_vec();
            edit(structure.kind, &mut formatted_area);
            formatted_area[1] = formatted_area.len() as u8;
            out.extend_from_slice(&formatted_area);
            for text in &structure.strings {
                out.extend_from_slice(text.as_bytes());
                out.push(0);
            }
            let has_no_strings = structure.strings.is_empty();
            if has_no_strings {
                out.push(0);
            }
            out.push(0);
        }
        out
    }

    #[test]
    fn an_old_smbios_version_loses_fields_instead_of_bytes() {
        const SMBIOS_2_3_MEMORY_DEVICE_LENGTH: usize = 0x1B;
        let bytes = rebuild(&decode_hex(REAL_TABLE), |kind, formatted_area| {
            if kind == MEMORY_DEVICE {
                formatted_area.truncate(SMBIOS_2_3_MEMORY_DEVICE_LENGTH);
            }
        });

        let inventory = from_dmi(&bytes);
        assert_eq!(inventory.modules.len(), 4);
        let first = &inventory.modules[0];
        assert_eq!(first.kind, "DDR5");
        assert_eq!(first.speed_mts, Some(5600));
        assert_eq!(first.part_number.as_deref(), Some("KF564C32-16"));
        assert_eq!(first.rank, None);
        assert_eq!(first.configured_mts, None);
    }

    #[test]
    fn a_large_module_comes_from_the_extended_size_field() {
        let bytes = rebuild(&decode_hex(REAL_TABLE), |kind, formatted_area| {
            if kind == MEMORY_DEVICE {
                formatted_area[0x0C..0x0E].copy_from_slice(&0x7FFFu16.to_le_bytes());
                formatted_area[0x1C..0x20].copy_from_slice(&(64u32 * 1024).to_le_bytes());
            }
        });

        let inventory = from_dmi(&bytes);
        assert_eq!(inventory.modules.len(), 4);
        assert_eq!(inventory.modules[0].size_bytes, 64 * 1024 * 1024 * 1024);
    }

    #[test]
    fn an_empty_slot_is_counted_but_not_listed() {
        let mut emptied = 0;
        let bytes = rebuild(&decode_hex(REAL_TABLE), |kind, formatted_area| {
            if kind == MEMORY_DEVICE && emptied < 2 {
                formatted_area[0x0C..0x0E].copy_from_slice(&0u16.to_le_bytes());
                emptied += 1;
            }
        });

        let inventory = from_dmi(&bytes);
        assert_eq!(inventory.total_slots, 4);
        assert_eq!(inventory.empty_slots, 2);
        assert_eq!(inventory.modules.len(), 2);
    }

    #[test]
    fn an_unreadable_table_yields_nothing_so_the_caller_escalates() {
        let raw = parse("@@edac\n@@dmi\n@@end\n").expect("sentinel present");
        assert!(raw.is_empty());
        assert_eq!(inventory(&raw).source, None);
    }

    #[test]
    fn a_truncated_read_is_an_error_not_an_empty_host() {
        let table = format!("@@edac\n@@dmi\n{}", &REAL_TABLE[..200]);
        assert!(parse(&table).is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn hex_decoding_stops_at_the_first_thing_that_is_not_a_whole_byte() {
        assert_eq!(decode_hex(" 00 7f ff\n 10 20"), [0x00, 0x7F, 0xFF, 0x10, 0x20]);
        assert_eq!(decode_hex("00 01 sudo: a password is required 02"), [0x00, 0x01]);
        assert_eq!(decode_hex("00 7 01"), [0x00]);
    }

    #[test]
    fn reads_the_edac_fallback_splitting_buffering_from_type() {
        let raw = parse(concat!(
            "@@edac\n",
            "slot /sys/devices/system/edac/mc/mc0/dimm0\n",
            "dimm_label CPU_SrcID#0_MC#0_Chan#0_DIMM#0\n",
            "dimm_location channel 0 slot 0\n",
            "dimm_mem_type Registered-DDR4\n",
            "size 32768\n",
            "slot /sys/devices/system/edac/mc/mc0/dimm1\n",
            "dimm_label \n",
            "dimm_mem_type Unknown\n",
            "size 0\n",
            "@@dmi\n@@end\n",
        ))
        .expect("sentinel present");

        let inventory = inventory(&raw);
        assert_eq!(inventory.source, Some("edac"));
        assert_eq!(inventory.total_slots, 2);
        assert_eq!(inventory.empty_slots, 1);
        assert_eq!(inventory.modules.len(), 1);

        let module = &inventory.modules[0];
        assert_eq!(module.locator, "CPU_SrcID#0_MC#0_Chan#0_DIMM#0");
        assert_eq!(module.kind, "DDR4");
        assert_eq!(module.detail, ["Registered"]);
        assert_eq!(module.size_bytes, 32 * 1024 * 1024 * 1024);
        assert_eq!(module.bank.as_deref(), Some("channel 0 slot 0"));
        assert_eq!(module.part_number, None);
    }

    #[test]
    fn dmi_outranks_edac_when_both_answer() {
        let raw = parse(&format!(
            "@@edac\nslot /sys/devices/system/edac/mc/mc0/dimm0\ndimm_mem_type DDR3\nsize 4096\n@@dmi\n{REAL_TABLE}@@end\n"
        ))
        .expect("sentinel present");
        let inventory = inventory(&raw);
        assert_eq!(inventory.source, Some("dmi"));
        assert_eq!(inventory.modules[0].kind, "DDR5");
    }

    #[test]
    fn the_privileged_fragment_survives_fish_and_csh() {
        crate::ssh::collector::assert_login_shell_safe(PRIVILEGED_COMMAND);
    }

    #[test]
    fn the_collector_script_has_no_carriage_returns_after_normalising() {
        assert!(!COLLECT_SCRIPT.replace("\r\n", "\n").contains('\r'));
        assert!(COLLECT_SCRIPT.contains("@@end"));
    }
}
