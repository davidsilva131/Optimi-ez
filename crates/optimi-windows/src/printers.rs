use optimi_domain::model::PrinterPresence;
use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::Graphics::Printing::{
    EnumPrintersW, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL,
};
use windows::core::PCWSTR;

const PRINTER_LEVEL: u32 = 4;
const PRINTER_FLAGS: u32 = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;

pub(crate) fn presence() -> PrinterPresence {
    let mut needed = 0u32;
    let mut returned = 0u32;
    match unsafe {
        EnumPrintersW(
            PRINTER_FLAGS,
            PCWSTR::null(),
            PRINTER_LEVEL,
            None,
            &mut needed,
            &mut returned,
        )
    } {
        Ok(()) => {
            if needed == 0 {
                conclude(returned, needed)
            } else {
                enumerate(needed)
            }
        }
        Err(error) => {
            if crate::win32_code(error) == ERROR_INSUFFICIENT_BUFFER.0 {
                enumerate(needed)
            } else {
                PrinterPresence::Unknown
            }
        }
    }
}

fn enumerate(size: u32) -> PrinterPresence {
    if size == 0 {
        return PrinterPresence::Unknown;
    }
    let mut buffer = vec![0u8; size as usize];
    let mut needed = 0u32;
    let mut returned = 0u32;
    match unsafe {
        EnumPrintersW(
            PRINTER_FLAGS,
            PCWSTR::null(),
            PRINTER_LEVEL,
            Some(&mut buffer),
            &mut needed,
            &mut returned,
        )
    } {
        Ok(()) => conclude(returned, needed),
        Err(_) => PrinterPresence::Unknown,
    }
}

fn conclude(returned: u32, needed: u32) -> PrinterPresence {
    if returned > 0 {
        PrinterPresence::Present
    } else if needed == 0 {
        PrinterPresence::None
    } else {
        PrinterPresence::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_completed_enumeration_without_queues_confirms_absence() {
        assert_eq!(conclude(0, 0), PrinterPresence::None);
    }

    #[test]
    fn any_enumerated_queue_means_printers_are_present() {
        assert_eq!(conclude(1, 0), PrinterPresence::Present);
        assert_eq!(conclude(3, 384), PrinterPresence::Present);
    }

    #[test]
    fn a_success_without_queues_but_with_pending_data_is_unknown() {
        assert_eq!(conclude(0, 384), PrinterPresence::Unknown);
    }

    #[test]
    fn enumeration_covers_local_and_connection_queues_at_level_four() {
        assert_eq!(PRINTER_FLAGS, PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS);
        assert_eq!(PRINTER_LEVEL, 4);
    }
}
