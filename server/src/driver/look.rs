use crate::state::logging::do_character_log;
use core::string_operations::c_string_to_str;
use core::types::FontColor;

/// Show the description and available slots for a rat-eye (driver 17)
///
/// # Arguments
///
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index used by this function.
/// * `item_idx` - Index passed to `look_rat_eye`.
pub fn look_rat_eye(
    items: &[core::types::Item],
    item_templates: &[core::types::Item],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    item_idx: usize,
) {
    // Print description
    let description = items[item_idx].description;
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("{}\n", c_string_to_str(&description)),
    );

    // For the first 9 data slots, if a template id is present, show its name
    for n in 0..9 {
        let temp_id = items[item_idx].data[n] as usize;
        if temp_id != 0 {
            let name = item_templates[temp_id].get_name().to_owned();
            do_character_log(
                characters,
                outbox,
                cn,
                FontColor::Yellow,
                &format!("The slot for a {} is free.\n", name),
            );
        }
    }
}

/// Show the description and remaining charges for a spell scroll (driver 48)
///
/// # Arguments
///
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index used by this function.
/// * `item_idx` - Index passed to `look_spell_scroll`.
pub fn look_spell_scroll(
    items: &[core::types::Item],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    item_idx: usize,
) {
    let description = items[item_idx].description;
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("{}\n", c_string_to_str(&description)),
    );

    let charges = items[item_idx].data[2] as i32;
    let suffix = if charges == 1 { "" } else { "s" }; // "charge" vs "charges"
    do_character_log(
        characters,
        outbox,
        cn,
        FontColor::Yellow,
        &format!("There are {} charge{} left.\n", charges, suffix),
    );
}

/// Dispatch based on the item's look driver
///
/// # Arguments
///
/// * `items` - Item table.
/// * `item_templates` - Item template table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Character index used by this function.
/// * `item_idx` - Index passed to `look_driver`.
pub fn look_driver(
    items: &[core::types::Item],
    item_templates: &[core::types::Item],
    characters: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    item_idx: usize,
) {
    let driver = items[item_idx].driver;
    match driver {
        17 => look_rat_eye(items, item_templates, characters, outbox, cn, item_idx),
        48 => look_spell_scroll(items, characters, outbox, cn, item_idx),
        _ => log::warn!("Unknown look_driver {}", driver),
    }
}
