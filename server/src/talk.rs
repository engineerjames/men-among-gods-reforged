use crate::state::combat::may_attack_msg;
use crate::state::logging::{do_character_log, do_sayx};
use core::constants::{CT_COMPANION, NT_GOTMISS, SERVER_MAPX, SERVER_MAPY, TICKS};
use core::ranks::Rank;
use core::string_operations::c_string_to_str;

use crate::game_state::GameState;
use core::types::Character;

struct Know {
    word: [&'static str; 20],
    value: i32,
    area: i32,
    temp: i32,
    answer: &'static str,
    special: i32,
}

const HEALTH: i32 = 1;
const SHOP: i32 = 2;
const GREET: i32 = 3;
const WHOAMI: i32 = 4;
const WHERE: i32 = 5;
const STOP: i32 = 6;
const MOVE: i32 = 7;
const ATTACK: i32 = 8;
const WAIT: i32 = 9;
const FOLLOW: i32 = 10;
const TIME: i32 = 11;
const POINTS: i32 = 12;
const BUYGOLD: i32 = 13;
const BUYHEALTH: i32 = 14;
const BUYMANA: i32 = 15;
const BUYEXP: i32 = 16;
const TRANSFER: i32 = 17;
const SPELLINFO: i32 = 18;
const QUIET: i32 = 19;

const AR_GENERAL: i32 = 0;
const AR_THIEF: i32 = 1;
const AR_CASTLE: i32 = 2;
const AR_GROLM: i32 = 3;
const AR_ASTON: i32 = 4; // locations in aston
const AR_THIEF2: i32 = 5;
const AR_TOMB: i32 = 6;
const AR_JOE: i32 = 7;
const AR_PURPLE: i32 = 8;
const AR_SLORD: i32 = 9;
const AR_OUTLAW: i32 = 10;
const AR_MMAZE: i32 = 11;
const AR_LIZARD: i32 = 12;
const AR_UNDER_I: i32 = 13;
const AR_KNIGHT: i32 = 14;
const AR_MINE: i32 = 15;
const AR_STRONGHOLD: i32 = 16;
const AR_NEST: i32 = 17;

/* keep these in tune with RIDDLE_MIN_AREA/RIDDLE_MAX_AREA in Lab9.h! */
const AR_RIDDLE1: i32 = 21;
const AR_RIDDLE2: i32 = 22;
const AR_RIDDLE3: i32 = 23;
const AR_RIDDLE4: i32 = 24;
const AR_RIDDLE5: i32 = 25;
const RIDDLE_TEXT: &str = "If you bring me the right volume of the Book of Wisdom, I will tell you a riddle. To answer the riddle, just say the word the riddle asks for. If you answer correctly, I will bring you to the next stage of your quest.\n";

const AR_ALL: i32 = 12345;

static KNOW: [Know; 227] = [
    Know {
        word: [
            "!where", "!tavern", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The tavern lies in the north part of the city, on Temple Street.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!thief", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The Thieves House is located at the east end of Temple Street.",
        special: 0,
    },
    Know {
        word: [
            "!where", "?haunted", "!castle", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The Haunted Castle is in the south-east corner of the city, on Castle Way.",
        special: 0,
    },
    Know {
        word: [
            "!where", "?cursed", "!tomb", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The Cursed Tomb is in the north-east corner of the city, on Rose Street.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!joe", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "Joe's House is in the middle of Castle Way.",
        special: 0,
    },
    Know {
        word: [
            "!where",
            "?skeleton",
            "!lord",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The Skeleton Lord is in the dark, large building in the middle of Merchants Way.",
        special: 0,
    },
    Know {
        word: [
            "!where", "?templar", "!outlaw", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The Templar Outlaws live in a fortified building in the south-west corner of Aston.",
        special: 0,
    },
    Know {
        word: [
            "!where", "?magic", "!maze", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The Magic Maze is in the north-west corner of Aston.",
        special: 0,
    },
    Know {
        word: [
            "!where",
            "!labyrinth",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The entrance to the Labyrinth is in the middle of Merchants Way.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!random", "?dungeon", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The entrance to the Random Dungeon is in the middle of Merchants Way.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!bank", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The bank is in the north west corner of thy city, on Temple Street.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!shop", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "Most shops are on Merchants Way.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!buy", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "Most shops are on Merchants Way.",
        special: 0,
    },
    Know {
        word: [
            "!have", "!no", "!money", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "You might find some valuable stuff in the Donations Room in one of the temples.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!temple", "!street", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The Temple Street is in the northern part of the city. It goes from the east to the west end of Aston.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!castle", "!way", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The Temple Street is in the south-east corner of the city.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!south", "!end", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "South End? That's a street in the south-west corner of Aston.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!rose", "!street", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "Rose Street is on the eastern border of the city.",
        special: 0,
    },
    Know {
        word: [
            "!where",
            "!merchant",
            "!way",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The Merchants Way divides the city in the middle. It goes from north to south.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!new", "!street", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "New Street is on the western border of Aston.",
        special: 0,
    },
    Know {
        word: [
            "?where", "?what", "!aston", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "This city is called Aston. But you should know that!",
        special: 0,
    },
    Know {
        word: [
            "!where", "!temple", "?skua", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The Temple of Skua is in the eastern part of Temple Street.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!jamil", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "Jamil lives on Temple Street, a bit east of the Temple of Skua.",
        special: 0,
    },
    Know {
        word: [
            "!who", "!jamil", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "Jamil? He's a merchant. Rumor has it he has some connections to the thieves.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!sirjan", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "Sirjan lives on Merchants Way. Fairly close to Damor's Shop.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!damor", "?shop", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "Damor's Magic Shop? It's on Merchants Way.",
        special: 0,
    },
    Know {
        word: [
            "!who", "!damor", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 5,
        area: AR_ASTON,
        temp: 0,
        answer: "Damor came into Aston about 60 years ago. Noboby knows where he came from. He is very powerful, so no one dared to ask.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "!damor", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 5,
        area: AR_ASTON,
        temp: 0,
        answer: "Damor came into Aston about 60 years ago. Noboby knows where he came from. He is very powerful, so no one dared to ask.",
        special: 0,
    },
    Know {
        word: [
            "!ratling", "?eye", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "You'd best ask Robin about that. He lives on South End.",
        special: 0,
    },
    Know {
        word: [
            "!underground",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "You'd best ask Robin about that. He lives on South End.",
        special: 0,
    },
    Know {
        word: [
            "!azrael", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "You'd best ask Robin about that. He lives on South End.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!mine", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "The mine is north of the Temple of Skua.",
        special: 0,
    },
    Know {
        word: [
            "?what", "?where", "?good", "!start", "?place", "?", "", "", "", "", "", "", "", "",
            "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "A good place to start your adventurer's life? You'd best talk to Jamil.",
        special: 0,
    },
    Know {
        word: [
            "?tell", "?where", "?good", "!start", "?place", "?", "", "", "", "", "", "", "", "",
            "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_ASTON,
        temp: 0,
        answer: "A good place to start your adventurer's life? You'd best talk to Jamil.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!thief", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_THIEF,
        temp: 25,
        answer: "The Thieves House is located at the east end of Temple Street.",
        special: 0,
    },
    Know {
        word: [
            "!where", "?thief", "!house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_THIEF,
        temp: 25,
        answer: "The Thieves House is located at the east end of Temple Street.",
        special: 0,
    },
    Know {
        word: [
            "!locked", "!door", "!thief", "?house", "?", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "", "",
        ],
        value: 25,
        area: AR_THIEF,
        temp: 25,
        answer: "There are two locked doors in the Thieves House. For the first, you'll easily find the key.",
        special: 0,
    },
    Know {
        word: [
            "!second", "!door", "!thief", "?house", "?", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "", "",
        ],
        value: 25,
        area: AR_THIEF,
        temp: 25,
        answer: "The second locked door in the Thieves House? Don't go there!.",
        special: 0,
    },
    Know {
        word: [
            "!danger", "!thief", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_THIEF,
        temp: 25,
        answer: "What would you expect in the Thieves' House? Thieves of course. They're very poor fighters.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "!thief", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_THIEF,
        temp: 25,
        answer: "What would you expect in the Thieves' House? Thieves of course. They're very poor fighters.",
        special: 0,
    },
    Know {
        word: [
            "!who", "!thief", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_THIEF,
        temp: 25,
        answer: "What would you expect in the Thieves' House? Thieves of course. They're very poor fighters.",
        special: 0,
    },
    Know {
        word: [
            "!why", "", "?want", "!amulet", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_THIEF,
        temp: 25,
        answer: "The thieves stole my amulet. I want it back.",
        special: 0,
    },
    Know {
        word: [
            "!what", "!amulet", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 25,
        area: AR_THIEF,
        temp: 25,
        answer: "It's just a small, golden amulet.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "!amulet", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 25,
        area: AR_THIEF,
        temp: 25,
        answer: "It's just a small, golden amulet.",
        special: 0,
    },
    Know {
        word: [
            "!where", "?haunted", "!castle", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_CASTLE,
        temp: 28,
        answer: "The Haunted Castle is in the south-east corner of the city, on Castle Way.",
        special: 0,
    },
    Know {
        word: [
            "!locked", "!door", "?haunted", "?castle", "?", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "", "",
        ],
        value: 50,
        area: AR_CASTLE,
        temp: 28,
        answer: "My guess is that you'll have to find the keys for the locked doors in the Haunted Castle, %s.",
        special: 0,
    },
    Know {
        word: [
            "!key", "?haunted", "?castle", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 50,
        area: AR_CASTLE,
        temp: 28,
        answer: "Not all walls are what they seem to be in the Haunted Castle, %s.",
        special: 0,
    },
    Know {
        word: [
            "!danger", "?haunted", "?castle", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 25,
        area: AR_CASTLE,
        temp: 28,
        answer: "There are ghosts in the Haunted Castle. They'll curse you! It takes a Corporal to survive that.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "?haunted", "?castle", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 25,
        area: AR_CASTLE,
        temp: 28,
        answer: "There are ghosts in the Haunted Castle. They'll curse you! It takes a Corporal to survive that.",
        special: 0,
    },
    Know {
        word: [
            "!who", "!in", "?haunted", "?castle", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 25,
        area: AR_CASTLE,
        temp: 28,
        answer: "There are ghosts in the Haunted Castle. They'll curse you! It takes a Corporal to survive that.",
        special: 0,
    },
    Know {
        word: [
            "!why", "?want", "!belt", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 25,
        area: AR_CASTLE,
        temp: 28,
        answer: "I need the belt for my research.",
        special: 0,
    },
    Know {
        word: [
            "!what", "!belt", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 25,
        area: AR_CASTLE,
        temp: 28,
        answer: "It's a golden belt with a magical enchantment.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "!belt", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 25,
        area: AR_CASTLE,
        temp: 28,
        answer: "It's a golden belt with a magical enchantment.",
        special: 0,
    },
    Know {
        word: [
            "!where", "?cursed", "!tomb", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_TOMB,
        temp: 50,
        answer: "The Cursed Tomb is in the north-east corner of the city, on Rose Street.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!ruby", "?cursed", "?tomb", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 25,
        area: AR_TOMB,
        temp: 50,
        answer: "The ruby is in a hidden area in the Cursed Tomb.",
        special: 0,
    },
    Know {
        word: [
            "!how", "!hidden", "?cursed", "?tomb", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 50,
        area: AR_TOMB,
        temp: 50,
        answer: "There are some illusionary walls in the Cursed Tomb.",
        special: 0,
    },
    Know {
        word: [
            "!danger", "?cursed", "?tomb", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_TOMB,
        temp: 50,
        answer: "The Cursed Tomb is inhibitated by skeletons. They're poor fighters, but you need strong armor to survive their magic.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "?cursed", "?tomb", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_TOMB,
        temp: 50,
        answer: "The Cursed Tomb is inhibitated by skeletons. They're poor fighters, but you need strong armor to survive their magic.",
        special: 0,
    },
    Know {
        word: [
            "!who", "!in", "?cursed", "?tomb", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_TOMB,
        temp: 50,
        answer: "The Cursed Tomb is inhibitated by skeletons. They're poor fighters, but you need strong armor to survive their magic.",
        special: 0,
    },
    Know {
        word: [
            "!why", "?want", "!ruby", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 25,
        area: AR_TOMB,
        temp: 50,
        answer: "The ruby will help me with my magical experiments.",
        special: 0,
    },
    Know {
        word: [
            "!what", "!ruby", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 25,
        area: AR_TOMB,
        temp: 50,
        answer: "It's a gem with magical properties. Rubies are used to build magical items.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "!ruby", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 25,
        area: AR_TOMB,
        temp: 50,
        answer: "It's a gem with magical properties. Rubies are used to build magical items.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!joe", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_JOE,
        temp: 64,
        answer: "Joe's House is in the middle of Castle Way.",
        special: 0,
    },
    Know {
        word: [
            "!danger", "?joe", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_JOE,
        temp: 64,
        answer: "It might be wise to assure that Joe will not get any help when you attack him.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "?joe", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 25,
        area: AR_JOE,
        temp: 64,
        answer: "It might be wise to assure that Joe will not get any help when you attack him.",
        special: 0,
    },
    Know {
        word: [
            "!why", "?want", "?bronze", "!armor", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 25,
        area: AR_JOE,
        temp: 64,
        answer: "The bronze armor was a gift from my father. Joe stole it.",
        special: 0,
    },
    Know {
        word: [
            "!what", "?bronze", "!armor", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_JOE,
        temp: 64,
        answer: "The bronze armor was a gift from my father. Joe stole it.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "?bronze", "!armor", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_JOE,
        temp: 64,
        answer: "The bronze armor was a gift from my father. Joe stole it.",
        special: 0,
    },
    Know {
        word: [
            "?black",
            "!stronghold",
            "!coin",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 25,
        area: AR_STRONGHOLD,
        temp: 72,
        answer: "Bring me one of the black candles from the Stronghold, and I'll give you the star part of the coin.",
        special: 0,
    },
    Know {
        word: [
            "!help",
            "?need",
            "?stronghold",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_STRONGHOLD,
        temp: 518,
        answer: "Every few hours a horde of monsters from the Black Stronghold is attacking our outpost or the city entrance. If you could help PROTECT these places, or - even better - enter the STRONGHOLD and stop the monsters, we'd reward you.",
        special: 0,
    },
    Know {
        word: [
            "!protect",
            "?outpost",
            "?city",
            "?entrance",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_STRONGHOLD,
        temp: 518,
        answer: "Wait close to one of these points till the guards there shout alert. Then help them in the fight. They'll report your success and you can collect your REWARD here afterwards.",
        special: 0,
    },
    Know {
        word: [
            "!reward",
            "?protect",
            "?city",
            "?stronghold",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_STRONGHOLD,
        temp: 518,
        answer: "Depending on your success you will get money, potions or experience. Ask about your POINTS...",
        special: 0,
    },
    Know {
        word: [
            "!stronghold",
            "?enter",
            "?attack",
            "?black",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_STRONGHOLD,
        temp: 518,
        answer: "The monsters are coming from the Black Stronghold. Some evil magic is creating them. As far as we know, this magic needs black candles. So if you can bring us some black candles we will know you were successful and REWARD you.",
        special: 0,
    },
    Know {
        word: [
            "!points", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_STRONGHOLD,
        temp: 518,
        answer: "You have %d points. You can BUY GOLD at one coin per point, BUY HEALING potions for 6 points, BUY MANA potions for 9 points or BUY EXPERIENCE at %d exp per point.",
        special: POINTS,
    },
    Know {
        word: [
            "!buy", "!gold", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_STRONGHOLD,
        temp: 518,
        answer: "",
        special: BUYGOLD,
    },
    Know {
        word: [
            "!buy", "!health", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_STRONGHOLD,
        temp: 518,
        answer: "",
        special: BUYHEALTH,
    },
    Know {
        word: [
            "!buy", "!healing", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_STRONGHOLD,
        temp: 518,
        answer: "",
        special: BUYHEALTH,
    },
    Know {
        word: [
            "!buy", "!mana", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_STRONGHOLD,
        temp: 518,
        answer: "",
        special: BUYMANA,
    },
    Know {
        word: [
            "!buy", "!exp", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_STRONGHOLD,
        temp: 518,
        answer: "",
        special: BUYEXP,
    },
    Know {
        word: [
            "!where", "!mine", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_MINE,
        temp: 0,
        answer: "The mine is north of the Temple of Skua.",
        special: 0,
    },
    Know {
        word: [
            "!danger", "!mine", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_MINE,
        temp: 0,
        answer: "Mining can be dangerous. Place supporting beams to prevent it from collapsing. And don't go into the lower levels too early.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "!mine", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_MINE,
        temp: 0,
        answer: "The mine was opened only a few years ago. At first, it was a very profitable business. But the workers fled when some of them were killed by skeletons.",
        special: 0,
    },
    Know {
        word: [
            "!where",
            "?skeleton",
            "!lord",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_SLORD,
        temp: 90,
        answer: "The Skeleton Lord is in the dark, large building in the middle of Merchants Way.",
        special: 0,
    },
    Know {
        word: [
            "!where",
            "!potion",
            "?skeleton",
            "?lord",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 50,
        area: AR_SLORD,
        temp: 90,
        answer: "The potion the Skeleton Lord has could be in a hidden area.",
        special: 0,
    },
    Know {
        word: [
            "!danger",
            "?skeleton",
            "?lord",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 50,
        area: AR_SLORD,
        temp: 90,
        answer: "The Skeleton Lord still has some guards who will protect him. A bold Sergeant should be able to kill them.",
        special: 0,
    },
    Know {
        word: [
            "!tell",
            "?skeleton",
            "?lord",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 50,
        area: AR_SLORD,
        temp: 90,
        answer: "The Skeleton Lord still has some guards who will protect him. A bold Sergeant should be able to kill them.",
        special: 0,
    },
    Know {
        word: [
            "!who",
            "!in",
            "?skeleton",
            "?lord",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 50,
        area: AR_SLORD,
        temp: 90,
        answer: "The Skeleton Lord still has some guards who will protect him. A bold Sergeant should be able to kill them.",
        special: 0,
    },
    Know {
        word: [
            "!why", "?want", "!potion", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_SLORD,
        temp: 90,
        answer: "I created the potion when the lord was still alive. Now that he turned into a skeleton, he has no more need for it.",
        special: 0,
    },
    Know {
        word: [
            "!what", "!potion", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 25,
        area: AR_SLORD,
        temp: 90,
        answer: "It's a greater healing potion. I created the potion when the lord was still alive.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "!potion", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 25,
        area: AR_SLORD,
        temp: 90,
        answer: "It's a greater healing potion. I created the potion when the lord was still alive.",
        special: 0,
    },
    Know {
        word: [
            "!where", "?templar", "!outlaw", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_OUTLAW,
        temp: 91,
        answer: "The Templar Outlaws live in a fortified building in the south-west corner of Aston.",
        special: 0,
    },
    Know {
        word: [
            "!danger", "?templar", "?outlaw", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_OUTLAW,
        temp: 91,
        answer: "The Templar Outlaws are very skilled fighters, and there are many of them. A Staff Sergeant could try to attack them.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "?templar", "?outlaw", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_OUTLAW,
        temp: 91,
        answer: "The Templar Outlaws are very skilled fighters, and there are many of them. A Staff Sergeant could try to attack them.",
        special: 0,
    },
    Know {
        word: [
            "!why",
            "?want",
            "?barbarian",
            "!sword",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_OUTLAW,
        temp: 91,
        answer: "It's a good weapon. I like it. And the templars are outlaws, taking from them is not stealing...",
        special: 0,
    },
    Know {
        word: [
            "!what",
            "?barbarian",
            "!sword",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_OUTLAW,
        temp: 91,
        answer: "The barbarian sword is an old weapon. It was made by an now extinct race of barbarians.",
        special: 0,
    },
    Know {
        word: [
            "!tell",
            "?barbarian",
            "!sword",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_OUTLAW,
        temp: 91,
        answer: "The barbarian sword is an old weapon. It was made by an now extinct race of barbarians.",
        special: 0,
    },
    Know {
        word: [
            "?second", "!door", "?thief", "?house", "?", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "", "",
        ],
        value: 25,
        area: AR_THIEF2,
        temp: 107,
        answer: "The second locked door in the Thieves House? You might have to pick the lock.",
        special: 0,
    },
    Know {
        word: [
            "!danger", "?thief", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_THIEF2,
        temp: 107,
        answer: "Be careful behind the second locked door in the Thieves House. The thieves there know how to fight.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "?thief", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_THIEF2,
        temp: 107,
        answer: "Be careful behind the second locked door in the Thieves House. The thieves there know how to fight.",
        special: 0,
    },
    Know {
        word: [
            "!who", "?thief", "?house", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_THIEF2,
        temp: 107,
        answer: "Be careful behind the second locked door in the Thieves House. The thieves there know how to fight.",
        special: 0,
    },
    Know {
        word: [
            "!why", "?want", "?ruby", "!amulet", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 25,
        area: AR_THIEF2,
        temp: 107,
        answer: "The Ruby Amulet belongs to me. A few days after I showed it to Jamil it vanished. I'm sure the thieves took it.",
        special: 0,
    },
    Know {
        word: [
            "!what", "?ruby", "!amulet", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_THIEF2,
        temp: 107,
        answer: "It's a small golden amulet with a big ruby on it. It increases your ability to cast magic spells.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "?ruby", "!amulet", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_THIEF2,
        temp: 107,
        answer: "It's a small golden amulet with a big ruby on it. It increases your ability to cast magic spells.",
        special: 0,
    },
    Know {
        word: [
            "!where", "?magic", "!maze", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_MMAZE,
        temp: 108,
        answer: "The Magic Maze is in the north-west corner of Aston.",
        special: 0,
    },
    Know {
        word: [
            "!danger", "?magic", "?maze", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 50,
        area: AR_MMAZE,
        temp: 108,
        answer: "The Magic Maze is full of traps. Be careful and look for all clues you can get. There's also a powerful sorceress you will have to fight.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "?magic", "?maze", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 50,
        area: AR_MMAZE,
        temp: 108,
        answer: "The Magic Maze is full of traps. Be careful and look for all clues you can get. There's also a powerful sorceress you will have to fight.",
        special: 0,
    },
    Know {
        word: [
            "!who", "?magic", "?maze", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 50,
        area: AR_MMAZE,
        temp: 108,
        answer: "The Magic Maze is full of traps. Be careful and look for all clues you can get. There's also a powerful sorceress you will have to fight.",
        special: 0,
    },
    Know {
        word: [
            "!tell",
            "sorceress",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 50,
        area: AR_MMAZE,
        temp: 108,
        answer: "The sorceress is called Jane. I don't know much about her, only that she killed a few people who survived her maze.",
        special: 0,
    },
    Know {
        word: [
            "!why", "?want", "!potion", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 25,
        area: AR_MMAZE,
        temp: 108,
        answer: "It's a very strong mana potion and I need it to complete a certain magic spell I've been studying for several years now.",
        special: 0,
    },
    Know {
        word: [
            "!what", "!potion", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 25,
        area: AR_MMAZE,
        temp: 108,
        answer: "It's a very strong mana potion.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "!potion", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 25,
        area: AR_MMAZE,
        temp: 108,
        answer: "It's a very strong mana potion.",
        special: 0,
    },
    Know {
        word: [
            "!where", "?stone", "!sword", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 109,
        answer: "Now where was that damn stone? Let me think. Ah! I remember. It's over there, in that corner.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!stone", "?sword", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 109,
        answer: "Now where was that damn stone? Let me think. Ah! I remember. It's over there, in that corner.",
        special: 0,
    },
    Know {
        word: [
            "?too", "?weak", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 109,
        answer: "If you're not strong enough to take the sword now, you might need some form of enchantment. Why not go to Damor's Shop and see if he can help?",
        special: 0,
    },
    Know {
        word: [
            "?not", "?strong", "?enough", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 109,
        answer: "If you're not strong enough to take the sword now, you might need some form of enchantment. Why not go to Damor's Shop and see if he can help?",
        special: 0,
    },
    Know {
        word: [
            "?how", "!take", "!sword", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 109,
        answer: "If you're not strong enough to take the sword now, you might need some form of enchantment. Why not go to Damor's Shop and see if he can help?",
        special: 0,
    },
    Know {
        word: [
            "?how", "!get", "!sword", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 109,
        answer: "If you're not strong enough to take the sword now, you might need some form of enchantment. Why not go to Damor's Shop and see if he can help?",
        special: 0,
    },
    Know {
        word: [
            "!why", "?want", "?stone", "!sword", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 109,
        answer: "I've been staring at this stone for years. Can't you imagine I want the matter settled so I can throw the damn stone away?",
        special: 0,
    },
    Know {
        word: [
            "!what", "?stone", "!sword", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 109,
        answer: "The sword in the stone in that corner.",
        special: 0,
    },
    Know {
        word: [
            "!tell", "?stone", "!sword", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 109,
        answer: "The sword in the stone in that corner.",
        special: 0,
    },
    Know {
        word: [
            "!how", "?create", "?mix", "?potion", "?life", "?", "", "", "", "", "", "", "", "", "",
            "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 111,
        answer: "If I knew how to mix the Potion of Life, I'd do it myself. All I can tell you is that you need three rare flowers.",
        special: 0,
    },
    Know {
        word: [
            "!what",
            "!ingredients",
            "?potion",
            "?life",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 111,
        answer: "All I can tell you is that you need three rare flowers to mix the Potion of Life.",
        special: 0,
    },
    Know {
        word: [
            "!why", "?want", "!potion", "?life", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 111,
        answer: "I'm sick. The Potion of Life would cure me.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!potion", "?life", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 111,
        answer: "I don't think you can find the Potion of life somewhere. You'll have to create it.",
        special: 0,
    },
    Know {
        word: [
            "!how", "?first", "?door", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 50,
        area: AR_GROLM,
        temp: 114,
        answer: "You need a key to get through the first door in the Grolm Gorge.",
        special: 0,
    },
    Know {
        word: [
            "!how", "!second", "?door", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 75,
        area: AR_GROLM,
        temp: 114,
        answer: "You need a crown to get through the second door in the Grolm Gorge.",
        special: 0,
    },
    Know {
        word: [
            "!how", "!third", "?door", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 75,
        area: AR_GROLM,
        temp: 114,
        answer: "You need a trident to get through the third door in the Grolm Gorge.",
        special: 0,
    },
    Know {
        word: [
            "!what", "!second", "?door", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 75,
        area: AR_GROLM,
        temp: 114,
        answer: "You need a crown to get through the second door in the Grolm Gorge.",
        special: 0,
    },
    Know {
        word: [
            "!what", "!third", "?door", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 75,
        area: AR_GROLM,
        temp: 114,
        answer: "You need a trident to get through the third door in the Grolm Gorge.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!key", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 100,
        area: AR_GROLM,
        temp: 114,
        answer: "The key for the first door in the Grolm Gorge is in a very hot place.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!crown", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 100,
        area: AR_GROLM,
        temp: 114,
        answer: "The crown from the Grolm Gorge? I'd expect the king wears it.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!trident", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 100,
        area: AR_GROLM,
        temp: 114,
        answer: "The trident from the Grolm Gorge? The Grolm Mages are said to use tridents.",
        special: 0,
    },
    Know {
        word: [
            "!what", "!key", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 100,
        area: AR_GROLM,
        temp: 114,
        answer: "The key is used to open the first door.",
        special: 0,
    },
    Know {
        word: [
            "!what", "!crown", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 100,
        area: AR_GROLM,
        temp: 114,
        answer: "The crown from the Grolm Gorge? It's used to open the second door.",
        special: 0,
    },
    Know {
        word: [
            "!what", "!trident", "?grolm", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 100,
        area: AR_GROLM,
        temp: 114,
        answer: "The trident from the Grolm Gorge? It's used to open the third door.",
        special: 0,
    },
    Know {
        word: [
            "!how", "?first", "?door", "?lizard", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 50,
        area: AR_LIZARD,
        temp: 162,
        answer: "You need a key to get through the first door in the Lizard Gorge.",
        special: 0,
    },
    Know {
        word: [
            "!how", "!second", "?door", "?lizard", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 75,
        area: AR_LIZARD,
        temp: 162,
        answer: "You need a key to get through the second door in the Lizard Gorge.",
        special: 0,
    },
    Know {
        word: [
            "!how", "!third", "?door", "?lizard", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 75,
        area: AR_LIZARD,
        temp: 162,
        answer: "You need a key to get through the third door in the Lizard Gorge.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!key", "?lizard", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 100,
        area: AR_LIZARD,
        temp: 162,
        answer: "The Merchants here will give you the keys for special items. Go to them to learn which items you need.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!coconut", "?lizard", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 100,
        area: AR_LIZARD,
        temp: 162,
        answer: "The coconut? Well, coconuts grow in trees, you know?",
        special: 0,
    },
    Know {
        word: [
            "!where", "!potion", "?agility", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 100,
        area: AR_LIZARD,
        temp: 162,
        answer: "You have to mix the Potion of Superior Agility from some flower which grow here.",
        special: 0,
    },
    Know {
        word: [
            "!where", "!teeth", "?lizard", "?", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "",
        ],
        value: 100,
        area: AR_LIZARD,
        temp: 162,
        answer: "Lizard's Teeth? I'd assume they have them in their mouths.",
        special: 0,
    },
    Know {
        word: [
            "!how",
            "?teeth",
            "!necklace",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 100,
        area: AR_LIZARD,
        temp: 162,
        answer: "To create the Lizard's Teeth Necklace, you need a leather string and teeth. One of the Merchants sells leather strings.",
        special: 0,
    },
    Know {
        word: [
            "?ratling", "!eye", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "Yes. I need them to create a very powerful stimulant. If you want to help me, buy a collector in Damor's shop and bring me a full set of Ratling's Eyes.",
        special: 0,
    },
    Know {
        word: [
            "!ratling", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "The Ratlings live below the city, in the Underground. They look like humans, except for the head, which resembles that of a rat. Be careful, some of the are very strong, and all of them can see in the dark.",
        special: 0,
    },
    Know {
        word: [
            "!stimulant",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "The stimulant will be extremely powerful. I'll be able to create two potions of it. You'll get one of them as payment.",
        special: 0,
    },
    Know {
        word: [
            "!potion", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "The potion will be extremely powerful stimulant. I'll be able to create two potions of it. You'll get one of them as payment.",
        special: 0,
    },
    Know {
        word: [
            "!payment", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "I can create two potions from a complete set of eyes. I'll give you one of them as payment.",
        special: 0,
    },
    Know {
        word: [
            "!how", "powerful", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "Very.",
        special: 0,
    },
    Know {
        word: [
            "!underground",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "The City Guards have recently discovered some holes in the ground of several buildings. They lead into a maze of rooms and corridors. It seems the thieves are using them too.",
        special: 0,
    },
    Know {
        word: [
            "!thief", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "A thief was trying to sell information about Azraels Helmet. A City Guard was chasing him, but he vanished in the Thief House. Later searches showed he used a hidden hole in the floor to escape.",
        special: 0,
    },
    Know {
        word: [
            "!azrael", "?helm", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "Lord Azrael of Aston once ruled this city. But he vanished during a fight in his castle. He possesed a powerful helmet, the Helm of Shadows.",
        special: 0,
    },
    Know {
        word: [
            "!castle", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "It is now the Haunted Castle. After Azrael vanished, it was abandoned. Now it's inhabitated by ghosts, and some say they hear Azraels cry in there.",
        special: 0,
    },
    Know {
        word: [
            "!helm", "?shadow", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 246,
        answer: "Lord Azrael's famous helmet, the Helm of Shadows. It's enhanced with powerful magic.",
        special: 0,
    },
    Know {
        word: [
            "?ratling", "!eye", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 343,
        answer: "Yes. I need it to complete my collection. Robin wants a full set and he promised be a powerful potion in exchange.",
        special: 0,
    },
    Know {
        word: [
            "!ratling", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 343,
        answer: "The Ratlings live below the city, in the Underground. They look like humans, except for the head, which resembles that of a rat. Be careful, some of the are very strong, and all of them can see in the dark.",
        special: 0,
    },
    Know {
        word: [
            "!underground",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 343,
        answer: "The City Guards have recently discovered some holes in the ground of several buildings. They lead into a maze of rooms and corridors. It seems the thieves are using them too.",
        special: 0,
    },
    Know {
        word: [
            "!thief", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 343,
        answer: "A thief was trying to sell information about Azraels Helmet. A City Guard was chasing him, but he vanished in the Thief House. Later searches showed he used a hidden hole in the floor to escape.",
        special: 0,
    },
    Know {
        word: [
            "!azrael", "?helm", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 343,
        answer: "Lord Azrael of Aston once ruled this city. But he vanished during a fight in his castle. He possesed a powerful helmet, the Helm of Shadows.",
        special: 0,
    },
    Know {
        word: [
            "!castle", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 343,
        answer: "It is now the Haunted Castle. After Azrael vanished, it was abandoned. Now it's inhabitated by ghosts, and some say they hear Azraels cry in there.",
        special: 0,
    },
    Know {
        word: [
            "!helm", "?shadow", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 100,
        area: AR_UNDER_I,
        temp: 343,
        answer: "Lord Azrael's famous helmet, the Helm of Shadows. It's enhanced with powerful magic.",
        special: 0,
    },
    Know {
        word: [
            "?what",
            "!bartering",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Bartering will help you to get better prices from merchants.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!enchant", "!weapon", "?", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Enchant Weapon is a magic spell. It will make your weapon stronger when you use it.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!recall", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Recall is a magic spell. It will teleport you back to the Temple of Skua when you use it. But beware, there is a small delay between casting and teleport.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!repair", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Repair? That's the ability to repair your equipment.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!stun", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Stun is a magic spell. If you can overcome your target's Resistance, he'll be unable to move for a few seconds.",
        special: 0,
    },
    Know {
        word: [
            "?what",
            "!lockpicking",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Lock-Picking?. It's used to pick locks, you know?",
        special: 0,
    },
    Know {
        word: [
            "?what",
            "!identify",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Identify is a magic spell. It'll give you some information about an item or person.",
        special: 0,
    },
    Know {
        word: [
            "?what",
            "!resistance",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Resistance is used against magic spells. If you're good at it, it's much harder to Curse or Stun you.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!bless", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Bless is a powerful spell. It increases all your abilities.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!curse", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Curse is a powerful spell. It decreases all your abilities.",
        special: 0,
    },
    Know {
        word: [
            "?what",
            "!guardian",
            "!angel",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "The spell Guardian Angel will lessen the effects of death on you. You can buy it from Damor, in Aston.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!heal", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Heal is a magic spell. You can use it to heal a persons injuries.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!gate", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "The last gate of the Labyrinth.",
        special: 0,
    },
    Know {
        word: [
            "?what",
            "!labyrinth",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "The Labyrinth. It's a huge maze full of dangers. If you survive it, you'll become a Seyan'Du.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!seyandu", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "The Seyan'Du are very powerful. They do not have the limitations other people have.",
        special: 0,
    },
    Know {
        word: [
            "?what",
            "!limitation",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "The Harakim are powerful sorcerers, the Templars strong fighters and the Mercenaries have a bit of both. But the Seyan'Du combine their abilities.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!templar", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "The Templars are powerful fighters. But they're not very good with magic.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!harakim", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "The Harakim are spellcasters. They don't fight very well.",
        special: 0,
    },
    Know {
        word: [
            "?what",
            "!mercenary",
            "?",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "A Mercenary is both, a fighter and a spellcaster.",
        special: 0,
    },
    Know {
        word: [
            "!who", "!skua", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Skua is the god of justice and order. He fights a perpetual battle against the Purple One.",
        special: 0,
    },
    Know {
        word: [
            "!who", "!purple", "!one", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "The Purple One? He's the god of chaos and disorder.",
        special: 0,
    },
    Know {
        word: [
            "?what", "!order", "?purple", "?one", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 10,
        area: AR_PURPLE,
        temp: 180,
        answer: "Our order, the Cult of the Purple One, does not believes in rules. Join us, and you can do whatever you want.",
        special: 0,
    },
    Know {
        word: [
            "?tell", "!order", "?purple", "?one", "?", "", "", "", "", "", "", "", "", "", "", "",
            "", "", "", "",
        ],
        value: 10,
        area: AR_PURPLE,
        temp: 180,
        answer: "Our order, the Cult of the Purple One, does not believes in rules. Join us, and you can do whatever you want.",
        special: 0,
    },
    Know {
        word: [
            "?how", "!join", "?order", "?purple", "?one", "?", "", "", "", "", "", "", "", "", "",
            "", "", "", "", "",
        ],
        value: 10,
        area: AR_PURPLE,
        temp: 180,
        answer: "If you join us, you will be able to kill your fellow players. But beware! Others can kill you as well, and this decision is irrevocable! Do you want to join?",
        special: 0,
    },
    Know {
        word: [
            "?what", "!happens", "!join", "?order", "?purple", "?one", "?", "", "", "", "", "", "",
            "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_PURPLE,
        temp: 180,
        answer: "If you join us, you will be able to kill your fellow players. But beware! Others can kill you as well, and this decision is irrevocable! Do you want to join?",
        special: 0,
    },
    Know {
        word: [
            "!yes", "!join", "?want", "!", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 10,
        area: AR_PURPLE,
        temp: 180,
        answer: "So be it. But you have to pass a test first: Kill me!",
        special: 0,
    },
    Know {
        word: [
            "!yes", "!", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_PURPLE,
        temp: 180,
        answer: "So be it. But you have to pass a test first: Kill me!",
        special: 0,
    },
    Know {
        word: [
            "!kill", "?you", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 10,
        area: AR_PURPLE,
        temp: 180,
        answer: "Yes. To join, you have to kill me. Go ahead, you coward!",
        special: 0,
    },
    Know {
        word: [
            "!poem", "?first", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 10,
        area: AR_KNIGHT,
        temp: 317,
        answer: "Where the sun rises in a clouded sky     A mere touch will reveal where hidden lie       A skull which, when enlighted, will give thee    A brave enemy and a precious key.",
        special: 0,
    },
    Know {
        word: [
            "!poem", "?second", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 10,
        area: AR_KNIGHT,
        temp: 317,
        answer: "A dark sky, a large tree                 Weavers work in crimson                         The corner of which guides thee                  To key's holder, the lord's son.",
        special: 0,
    },
    Know {
        word: [
            "!second", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_KNIGHT,
        temp: 317,
        answer: "A dark sky, a large tree                 Weavers work in crimson                         The corner of which guides thee                 To key's holder, the lord's son.",
        special: 0,
    },
    Know {
        word: [
            "!next", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_KNIGHT,
        temp: 317,
        answer: "A dark sky, a large tree                 Weavers work in crimson                         The corner of which guides thee                  To key's holder, the lord's son.",
        special: 0,
    },
    Know {
        word: [
            "!other", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_KNIGHT,
        temp: 317,
        answer: "A dark sky, a large tree                 Weavers work in crimson                         The corner of which guides thee                  To key's holder, the lord's son.",
        special: 0,
    },
    Know {
        word: [
            "?ice", "!egg", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_NEST,
        temp: 615,
        answer: "I heard that the ice gargoyles guard an ice egg in their nest. I'd be most grateful if you could bring it to me. But hurry, before it melts!",
        special: 0,
    },
    Know {
        word: [
            "?ice", "!cloak", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_NEST,
        temp: 615,
        answer: "The Ice Cloak is a fine piece of armor, but it melts in due time. I can give you one if you obtain an ice egg for me.",
        special: 0,
    },
    Know {
        word: [
            "!how", "!are", "!you", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "",
        special: HEALTH,
    },
    Know {
        word: [
            "!who", "!are", "!you", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "",
        special: WHOAMI,
    },
    Know {
        word: [
            "!where", "!are", "!you", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "",
        special: WHERE,
    },
    Know {
        word: [
            "!where", "!am", "!i", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "",
        special: WHERE,
    },
    Know {
        word: [
            "!buy", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "",
        special: SHOP,
    },
    Know {
        word: [
            "!sell", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "",
        special: SHOP,
    },
    Know {
        word: [
            "!shop", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "",
        special: SHOP,
    },
    Know {
        word: [
            "!exit", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Enter the backroom of a tavern to leave the game, %s.",
        special: 0,
    },
    Know {
        word: [
            "!hello", "!", "$", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "",
        special: GREET,
    },
    Know {
        word: [
            "!bye", "!", "$", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "Goodbye, %s.",
        special: 0,
    },
    Know {
        word: [
            "!thank", "?you", "!", "$", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "You're welcome, %s.",
        special: 0,
    },
    Know {
        word: [
            "!thank", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "You're welcome, %s.",
        special: 0,
    },
    Know {
        word: [
            "!stop", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: CT_COMPANION,
        answer: "",
        special: STOP,
    },
    Know {
        word: [
            "!move", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: CT_COMPANION,
        answer: "",
        special: MOVE,
    },
    Know {
        word: [
            "!attack", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: CT_COMPANION,
        answer: "",
        special: ATTACK,
    },
    Know {
        word: [
            "!wait", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: CT_COMPANION,
        answer: "",
        special: WAIT,
    },
    Know {
        word: [
            "!follow", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: CT_COMPANION,
        answer: "",
        special: FOLLOW,
    },
    Know {
        word: [
            "!transfer",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: CT_COMPANION,
        answer: "",
        special: TRANSFER,
    },
    Know {
        word: [
            "!geronimo",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: CT_COMPANION,
        answer: "",
        special: SPELLINFO,
    },
    Know {
        word: [
            "!time", "!what", "?", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
            "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: 0,
        answer: "",
        special: TIME,
    },
    Know {
        word: [
            "!quiet", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 0,
        area: AR_GENERAL,
        temp: CT_COMPANION,
        answer: "",
        special: QUIET,
    },
    Know {
        word: [
            "!riddle", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_RIDDLE1,
        temp: 899,
        answer: RIDDLE_TEXT,
        special: 0,
    },
    Know {
        word: [
            "!riddles", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_RIDDLE1,
        temp: 899,
        answer: RIDDLE_TEXT,
        special: 0,
    },
    Know {
        word: [
            "!riddle", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_RIDDLE2,
        temp: 905,
        answer: RIDDLE_TEXT,
        special: 0,
    },
    Know {
        word: [
            "!riddles", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_RIDDLE2,
        temp: 905,
        answer: RIDDLE_TEXT,
        special: 0,
    },
    Know {
        word: [
            "!riddle", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_RIDDLE3,
        temp: 911,
        answer: RIDDLE_TEXT,
        special: 0,
    },
    Know {
        word: [
            "!riddles", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_RIDDLE3,
        temp: 911,
        answer: RIDDLE_TEXT,
        special: 0,
    },
    Know {
        word: [
            "!riddle", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_RIDDLE4,
        temp: 912,
        answer: RIDDLE_TEXT,
        special: 0,
    },
    Know {
        word: [
            "!riddles", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_RIDDLE4,
        temp: 912,
        answer: RIDDLE_TEXT,
        special: 0,
    },
    Know {
        word: [
            "!riddle", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_RIDDLE5,
        temp: 913,
        answer: RIDDLE_TEXT,
        special: 0,
    },
    Know {
        word: [
            "!riddles", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
        ],
        value: 10,
        area: AR_RIDDLE5,
        temp: 913,
        answer: RIDDLE_TEXT,
        special: 0,
    },
];

use crate::effect::EffectManager;
use crate::god::God;
use crate::{driver, helpers};

/// Port of `obey(int cn, int co)` from `talk.cpp` using direct `GameState` access.
///
/// # Arguments
///
/// * `characters` - Character table.
/// * `cn` - Character index used by this function.
/// * `co` - Target or counterpart character index used by this function.
///
/// # Returns
///
/// * Value returned by `obey`.
pub fn obey(characters: &[core::types::Character], cn: usize, co: usize) -> i32 {
    // Check if co is the companion master (data[63])
    if characters[cn].data[63] == co as i32 {
        return 1;
    }
    // Check kindred and obedience flags (data[26] & data[28])
    if (characters[cn].data[26] & characters[co].kindred) != 0 && (characters[cn].data[28] & 1) != 0
    {
        return 2;
    }
    0
}

/// Port of `answer_spellinfo(int cn, int co)` from `talk.cpp`
///
/// Lists all active spells attached to the companion and speaks the name and remaining time.
/// If no spells are found, the companion tells the master it has no spells.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `items` - Item table.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Companion character (the one with spells)
/// * `co` - Master character (viewer)
pub fn answer_spellinfo(
    map: &[core::types::Map],
    items: &[core::types::Item],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    if obey(characters, cn, co) != 1 {
        return;
    }

    let mut found = false;

    for n in 0..20 {
        let spell_idx = characters[cn].spell[n] as usize;
        if spell_idx != 0 && core::types::Item::is_sane_item(spell_idx) {
            let minutes = items[spell_idx].active / (TICKS as u32 * 60);
            let seconds = (items[spell_idx].active / TICKS as u32) % 60;
            let name = items[spell_idx].get_name().to_owned();
            do_sayx(
                map,
                characters,
                outbox,
                cn,
                &format!("{}, for {}m {}s.", name, minutes, seconds),
            );
            found = true;
        }
    }

    if !found {
        do_sayx(
            map,
            characters,
            outbox,
            cn,
            "I have no spells on me at the moment.",
        );
    }
}

/// Port of `answer_transfer(int cn, int co)` from `talk.cpp`
///
/// Transfers the companion's accumulated experience to the master and destroys the companion.
/// The companion announces its obedience, visual FX are triggered, the master receives experience
/// and the companion entity is removed.
///
/// # Arguments
/// * `cn` - Companion character to transfer (and destroy)
/// * `co` - Master character who receives experience
pub fn answer_transfer(gs: &mut GameState, cn: usize, co: usize) {
    if obey(&gs.characters, cn, co) != 1 {
        return;
    }

    let companion_name = gs.characters[cn].get_name().to_owned();
    let exp_to_give = gs.characters[cn].data[28];
    let (cn_x, cn_y) = (gs.characters[cn].x, gs.characters[cn].y);
    let (co_x, co_y) = (gs.characters[co].x, gs.characters[co].y);
    let master_name = gs.characters[co].get_name().to_owned();

    do_sayx(
        &gs.map,
        &mut gs.characters,
        &mut gs.outbox,
        cn,
        &format!(
            "I'd prefer to die in battle, {}. But I shall obey my master.",
            master_name
        ),
    );

    gs.do_give_exp(co, exp_to_give, 1, -1);

    EffectManager::fx_add_effect(&mut gs.effects, 6, 0, i32::from(co_x), i32::from(co_y), 0);
    EffectManager::fx_add_effect(&mut gs.effects, 7, 0, i32::from(cn_x), i32::from(cn_y), 0);

    driver::die_companion(gs, cn);

    gs.characters[co].luck -= 1;

    log::info!(
        "Character {} transferred companion {} (exp: {})",
        co,
        companion_name,
        exp_to_give
    );
}

/// Port of `answer_follow(int cn, int co)` from `talk.cpp`
///
/// Commands a companion to follow its master:
/// - Clears temporary action data, stops attacking/goto actions
/// - Sets follow target (data[69]) and clears wait position
/// - Companion speaks confirmation
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Companion character
/// * `co` - Master character to follow
pub fn answer_follow(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    if obey(characters, cn, co) != 1 {
        return;
    }

    let co_name = {
        // Clear data[80..92]
        for n in 80..92 {
            characters[cn].data[n] = 0;
        }

        characters[cn].attack_cn = 0;
        characters[cn].goto_x = 0;
        characters[cn].goto_y = 0;
        characters[cn].misc_action = 0;

        characters[cn].data[69] = co as i32; // Set follow target
        characters[cn].data[29] = 0; // Clear wait position

        characters[co].get_name().to_owned()
    };
    do_sayx(map, characters, outbox, cn, &format!("Yes, {}!", co_name));
}

/// Port of `answer_wait(int cn, int co)` from `talk.cpp`
///
/// Commands a companion to wait at its current tile:
/// - Clears temporary action data, stops attacking/goto actions
/// - Stores wait position and facing (data[29..30]) and clears follow target
/// - Companion speaks confirmation
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Companion character
/// * `co` - Master character issuing the command
pub fn answer_wait(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    if obey(characters, cn, co) != 1 {
        return;
    }

    let co_name = {
        // Clear data[80..92]
        for n in 80..92 {
            characters[cn].data[n] = 0;
        }

        characters[cn].attack_cn = 0;
        characters[cn].goto_x = 0;
        characters[cn].goto_y = 0;
        characters[cn].misc_action = 0;

        // Set wait position and direction
        let x = i32::from(characters[cn].x);
        let y = i32::from(characters[cn].y);
        let dir = characters[cn].dir;

        characters[cn].data[29] = x + y * core::constants::SERVER_MAPX;
        characters[cn].data[30] = i32::from(dir);
        characters[cn].data[69] = 0; // Clear follow target

        characters[co].get_name().to_owned()
    };
    do_sayx(map, characters, outbox, cn, &format!("Yes, {}!", co_name));
}

/// Port of `answer_stop(int cn, int co)` from `talk.cpp`
///
/// Commands a companion to stop its current actions and resets action timers:
/// - Clears temporary action data and stops attacking/goto actions
/// - Clears behaviour flags and stores the current ticker in data[27]
/// - Companion acknowledges the command
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Companion character
/// * `co` - Master character issuing the command
pub fn answer_stop(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    if obey(characters, cn, co) == 0 {
        return;
    }

    let ticker = globals.ticker;
    let co_name = {
        // Clear data[80..92]
        for n in 80..92 {
            characters[cn].data[n] = 0;
        }

        characters[cn].attack_cn = 0;
        characters[cn].goto_x = 0;
        characters[cn].goto_y = 0;
        characters[cn].misc_action = 0;
        characters[cn].data[78] = 0;
        characters[cn].data[27] = ticker;

        characters[co].get_name().to_owned()
    };
    do_sayx(
        map,
        characters,
        outbox,
        cn,
        &format!("Yes master {}!", co_name),
    );
}

/// Port of `answer_move(int cn, int co)` from `talk.cpp`
///
/// Commands a companion to move to a random nearby tile:
/// - Picks a nearby target tile for `goto_x/goto_y` within map bounds
/// - Stops attacking and miscellaneous actions
/// - Companion acknowledges the command
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Companion character
/// * `co` - Master character issuing the command
pub fn answer_move(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    if obey(characters, cn, co) == 0 {
        return;
    }

    let co_name = {
        let cn_x = characters[cn].x;
        let cn_y = characters[cn].y;

        characters[cn].attack_cn = 0;
        characters[cn].goto_x =
            (i32::from(cn_x) + 4 - helpers::random_mod_i32(9)).clamp(0, SERVER_MAPX - 1) as u16;
        characters[cn].goto_y =
            (i32::from(cn_y) + 4 - helpers::random_mod_i32(9)).clamp(0, SERVER_MAPY - 1) as u16;
        characters[cn].misc_action = 0;

        characters[co].get_name().to_owned()
    };
    do_sayx(
        map,
        characters,
        outbox,
        cn,
        &format!("Yes master {}!", co_name),
    );
}

/// Port of `answer_attack(int cn, int co, char* text)` from `talk.cpp`
///
/// Instructs a companion to attack a named target parsed from `text`.
/// - Parses the target name from `text`, finds the closest matching active character
/// - Performs checks to avoid attacking the master or self and sets `attack_cn`/data[80]
/// - Companion announces the order
///
/// # Arguments
/// * `cn` - Companion character to perform the attack
/// * `co` - Master character issuing the command
/// * `text` - Spoken text containing the target name
pub fn answer_attack(gs: &mut GameState, cn: usize, co: usize, text: &str) {
    if obey(&gs.characters, cn, co) == 0 {
        return;
    }

    // Extract target name from text
    // Skip non-alphabetic characters then whitespace
    let mut start_pos = 0;
    for (i, c) in text.chars().enumerate() {
        if c.is_alphabetic() {
            start_pos = i;
            break;
        }
    }

    // Skip past the first alphabetic character and any following non-whitespace
    let mut found_space = false;
    for (i, c) in text[start_pos..].chars().enumerate() {
        if c.is_whitespace() {
            found_space = true;
        } else if found_space {
            start_pos += i;
            break;
        }
    }

    let remaining = &text[start_pos..];
    let target_name: String = remaining
        .chars()
        .take(45)
        .take_while(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect();

    if target_name.trim().is_empty() {
        return;
    }

    let target_name_lower = target_name.to_lowercase();

    // Find closest matching character
    let (best_target, best_dist) = {
        let characters = &gs.characters;
        let cn_x = i32::from(characters[cn].x);
        let cn_y = i32::from(characters[cn].y);
        let mut best = 9999;
        let mut bestn = 0;

        for (n, character) in characters.iter().enumerate().skip(1) {
            if character.used != core::constants::USE_ACTIVE {
                continue;
            }
            if character.flags & core::constants::CharacterFlags::Body.bits() != 0 {
                continue;
            }

            let char_name_lower = character.get_name().to_lowercase();
            if char_name_lower == target_name_lower {
                let dist =
                    (cn_x - i32::from(character.x)).abs() + (cn_y - i32::from(character.y)).abs();
                if dist < best {
                    best = dist;
                    bestn = n;
                }
            }
        }
        (bestn, best)
    };

    if best_target != 0 && best_dist < 40 {
        let co_name = gs.characters[co].get_name().to_owned();

        // Prevent attacks on self
        if best_target == co {
            do_sayx(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                &format!("But {}, I would never attack you!", co_name),
            );
            return;
        }
        if best_target == cn {
            do_sayx(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                &format!("You want me to attack myself? That's silly, {}!", co_name),
            );
            return;
        }

        if !may_attack_msg(
            &gs.map,
            &gs.characters,
            &mut gs.outbox,
            co,
            best_target,
            false,
        ) {
            do_sayx(
                &gs.map,
                &mut gs.characters,
                &mut gs.outbox,
                cn,
                &format!(
                    "The Gods would be angry if we did that, you didn't want to anger the Gods, {} did you?",
                    co_name
                ),
            );
            return;
        }

        let target_name = gs.characters[best_target].get_name().to_owned();

        let target_id = helpers::char_id(&gs.characters[best_target]) as usize;

        {
            let characters_mut = &mut gs.characters;
            if best_target <= u16::MAX as usize {
                characters_mut[cn].attack_cn = best_target as u16;
            }

            let idx = best_target | (target_id << 16);
            characters_mut[cn].data[80] = idx as i32;
            characters_mut[cn].data[80] = best_target as i32;
        }
        do_sayx(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            &format!("Yes {}, I will kill {}!", co_name, target_name),
        );

        // Notify target
        gs.do_notify_character(
            best_target as u32,
            i32::from(NT_GOTMISS),
            co as i32,
            0,
            0,
            0,
        );
    }
}

/// Port of `answer_quiet(int cn, int co)` from `talk.cpp`
///
/// Toggles whether a companion speaks/responds:
/// - If companion was quiet, restores template talkative flag and thanks master
/// - If companion was talkative, silences it by clearing the CHD_TALKATIVE flag
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `character_templates` - Character template table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Companion character
/// * `co` - Master character
pub fn answer_quiet(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    character_templates: &[core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    let is_talkative = characters[cn].data[core::constants::CHD_TALKATIVE] != 0;
    let template_talkative = {
        let cn_temp = characters[cn].temp as usize;
        if cn_temp < core::constants::MAXTCHARS {
            character_templates[cn_temp].data[core::constants::CHD_TALKATIVE]
        } else {
            0
        }
    };

    let co_name = characters[co].get_name().to_owned();

    if !is_talkative {
        characters[cn].data[core::constants::CHD_TALKATIVE] = template_talkative;
        do_sayx(
            map,
            characters,
            outbox,
            cn,
            &format!("Thank you, {}, for letting me talk again!", co_name),
        );
    } else {
        do_sayx(
            map,
            characters,
            outbox,
            cn,
            &format!("Yes {}, I will shut up now.", co_name),
        );
        characters[cn].data[core::constants::CHD_TALKATIVE] = 0;
    }
}

/// Port of `answer_health(int cn, int co)` from `talk.cpp`
///
/// Reports the companion's current health to the master using simple thresholds.
/// - Compares `a_hp` against derived thresholds and speaks an appropriate message
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - Companion character whose health is reported
/// * `co` - Master character listening
pub fn answer_health(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    let a_hp = characters[cn].a_hp;
    let hp5 = i32::from(characters[cn].hp[5]);
    let hp_max = hp5 * 550;
    let co_name = characters[co].get_name().to_owned();

    if a_hp > hp_max {
        do_sayx(
            map,
            characters,
            outbox,
            cn,
            &format!("I'm fine, {}.", co_name),
        );
    } else if a_hp > (hp5 * 250) {
        do_sayx(
            map,
            characters,
            outbox,
            cn,
            &format!("I don't feel so good, {}.", co_name),
        );
    } else {
        do_sayx(map, characters, outbox, cn, "I'm dying!!");
    }
}

/// Port of `answer_shop(int cn, int co)` from `talk.cpp`
///
/// Explains how to use the shop interface or tells the player that the NPC is not a merchant.
/// - If NPC is a merchant, instructs player to ALT+right-click to buy/sell
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - NPC being asked
/// * `co` - Player asking
pub fn answer_shop(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    let is_merchant = characters[cn].flags & core::constants::CharacterFlags::Merchant.bits() != 0;
    let co_name = characters[co].get_name().to_owned();

    if is_merchant {
        do_sayx(
            map,
            characters,
            outbox,
            cn,
            &format!(
                "Hold down ALT and right click on me to buy or sell, {}.",
                co_name
            ),
        );
    } else {
        do_sayx(
            map,
            characters,
            outbox,
            cn,
            &format!("I'm not a merchant, {}.", co_name),
        );
    }
}

/// Port of `answer_greeting(int cn, int co)` from `talk.cpp`
///
/// Dispatch quest greetings first, falling back to ordinary NPC template text.
/// - Replaces `%s` with the player's name
///
/// # Arguments
/// * `cn` - NPC character
/// * `co` - Player character being greeted
pub fn answer_greeting(gs: &mut GameState, cn: usize, co: usize) {
    if crate::dialogue::interact(gs, cn, co, crate::dialogue::Event::Greeting) {
        return;
    }
    if !c_string_to_str(&gs.characters[cn].text[2]).starts_with('#') {
        let name = gs.characters[co].get_name().to_owned();
        crate::driver::npc_saytext_n(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            2,
            Some(&name),
        );
    }
}

/// Port of `answer_whoami(int cn, int co)` from `talk.cpp`
///
/// NPC replies with its displayed name ("I am <name>.").
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - NPC character
/// * `_co` - (unused) Player who asked
pub fn answer_whoami(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    _co: usize,
) {
    let name = characters[cn].get_name().to_owned();
    do_sayx(map, characters, outbox, cn, &format!("I am {}.", name));
}

/// Port of `answer_where(int cn, int co)` from `talk.cpp`
///
/// Tells the player the NPC's current area or location.
///
/// Note: This currently uses a placeholder message; original implementation fetched area info.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - NPC character
/// * `_co` - (unused) Player who asked
pub fn answer_where(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    _co: usize,
) {
    // TODO: Implement get_area function
    do_sayx(map, characters, outbox, cn, "I am here."); // Placeholder until get_area is implemented
}

/// Port of `answer_time(int cn, int co)` from `talk.cpp`
///
/// Tells the current in-game day, year and time in Astonian Standard Time.
/// The day number is formatted with an ordinal suffix (st/nd/rd/th).
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `globals` - Global server state.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - NPC character speaking
/// * `_co` - (unused) Player who asked
pub fn answer_time(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    globals: &core::types::Global,
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    _co: usize,
) {
    let g = globals;
    let (day, year, hour, minute) = (g.mdday, g.mdyear, g.mdtime / 3600, (g.mdtime / 60) % 60);

    let suffix = match day {
        1 => "st",
        2 => "nd",
        3 => "rd",
        _ => "th",
    };

    do_sayx(
        map,
        characters,
        outbox,
        cn,
        &format!(
            "Today is the {}{} day of the Year {}. It is {}:{:02} Astonian Standard Time.\n",
            day, suffix, year, hour, minute
        ),
    );
}

/// Port of `stronghold_exp_per_pt(int cn)` from `talk.cpp`
///
/// Calculates how much experience is granted per stronghold point based on the character's
/// accumulated experience total. The value is clamped between 1 and 125.
///
/// # Arguments
/// * `cn` - Character whose experience is used to compute the rate
///
/// # Returns
/// Experience per point (clamped between 1 and 125)
pub fn stronghold_exp_per_pt(cn: &Character) -> i32 {
    let exp_per_pt = cn.points_tot / 45123;
    exp_per_pt.clamp(1, 125)
}

/// Port of `answer_points(int cn, int co, int nr)` from `talk.cpp`
///
/// Tells the player how many stronghold points they currently have and what they can
/// exchange them for (gold, health, mana, experience).
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - NPC character speaking
/// * `co` - Player character whose points are described
/// * `_know_idx` - Knowledge index that triggered this answer (unused)
pub fn answer_points(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
    _know_idx: usize,
) {
    let exp = stronghold_exp_per_pt(&characters[co]);
    let pts = characters[co].stronghold_points();

    do_sayx(
        map,
        characters,
        outbox,
        cn,
        &format!(
            "You have {} points. You can BUY GOLD at one coin per point, BUY HEALING potions for 6 points, BUY MANA potions for 9 points or BUY EXPerience at {} exp per point.",
            pts, exp
        ),
    );
}

/// Port of `answer_buygold(int cn, int co)` from `talk.cpp`
///
/// Exchanges up to 100 stronghold points for gold (1 point => 100 gold coins).
/// If the player has no points, the NPC refuses.
///
/// # Arguments
/// * `map` - World map tiles.
/// * `characters` - Character table.
/// * `outbox` - Queue for outgoing player chat and sounds.
/// * `cn` - NPC character handling the exchange
/// * `co` - Player character spending points
pub fn answer_buygold(
    map: &[core::types::Map],
    characters: &mut [core::types::Character],
    outbox: &mut crate::outbox::Outbox,
    cn: usize,
    co: usize,
) {
    let mut pts = characters[co].stronghold_points();
    pts = pts.min(100);

    if pts < 1 {
        {
            let message = &format!(
                "But you don't have any points to spend, {}!",
                characters[co].get_name()
            );
            do_sayx(map, characters, outbox, cn, message);
        };
        return;
    }

    let co_name = {
        characters[co].data[41] += pts;
        characters[co].gold += pts * 100;
        characters[co].get_name().to_owned()
    };
    do_sayx(
        map,
        characters,
        outbox,
        cn,
        &format!(
            "There you are, {}. {} gold coins. Thank you for your help!",
            co_name, pts
        ),
    );

    log::info!("Character {} bought gold from cityguard ({} pts)", co, pts);
}

/// Port of `answer_buyhealth(int cn, int co)` from `talk.cpp`
///
/// Exchanges 6 stronghold points for a healing potion. If the player does not have
/// enough points, the NPC informs them. The potion item is created and given to the player.
///
/// # Arguments
/// * `cn` - NPC vendor
/// * `co` - Player purchasing the potion
pub fn answer_buyhealth(gs: &mut GameState, cn: usize, co: usize) {
    let pts = gs.characters[co].stronghold_points();

    if pts < 6 {
        {
            let message = &format!(
                "But you don't have enough points to spend, {}!",
                gs.characters[co].get_name()
            );
            do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, message);
        };
        return;
    }

    gs.characters[co].data[41] += 6;

    if let Some(item_id) =
        God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 101)
    {
        God::give_character_item(gs, co, item_id);

        {
            let message = &format!(
                "There you are, {}. A healing potion. Thank you for your help!",
                gs.characters[co].get_name()
            );
            do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, message);
        };

        log::info!("Character {} bought healing potion from cityguard", co);
    }
}

/// Port of `answer_buymana(int cn, int co)` from `talk.cpp`
///
/// Exchanges 9 stronghold points for a mana potion. If the player does not have
/// enough points, the NPC informs them. The potion item is created and given to the player.
///
/// # Arguments
/// * `cn` - NPC vendor
/// * `co` - Player purchasing the potion
pub fn answer_buymana(gs: &mut GameState, cn: usize, co: usize) {
    let pts = gs.characters[co].stronghold_points();

    if pts < 9 {
        {
            let message = &format!(
                "But you don't have enough points to spend, {}!",
                gs.characters[co].get_name()
            );
            do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, message);
        };
        return;
    }

    gs.characters[co].data[41] += 9;

    if let Some(item_id) =
        God::create_item(&mut gs.items, &gs.item_templates, &mut gs.characters, 102)
    {
        God::give_character_item(gs, co, item_id);

        {
            let message = &format!(
                "There you are, {}. A mana potion. Thank you for your help!",
                gs.characters[co].get_name()
            );
            do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, message);
        };

        log::info!("Character {} bought mana potion from cityguard", co);
    }
}

/// Port of `answer_buyexp(int cn, int co)` from `talk.cpp`
///
/// Exchanges all available stronghold points for experience at the calculated rate.
/// - Deducts the points, awards experience and updates totals
/// - Triggers level check and informs the player
///
/// # Arguments
/// * `cn` - NPC vendor
/// * `co` - Player purchasing experience
pub fn answer_buyexp(gs: &mut GameState, cn: usize, co: usize) {
    let pts = gs.characters[co].stronghold_points();
    let exp = stronghold_exp_per_pt(&gs.characters[co]);

    if pts < 1 {
        {
            let message = &format!(
                "But you don't have any points to spend, {}!",
                gs.characters[co].get_name()
            );
            do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, message);
        };
        return;
    }

    let exp_multiplier = Rank::from_points(gs.characters[co].points_tot as u32).exp_bonus();
    let total_exp = f32::round(pts as f32 * exp as f32 * exp_multiplier) as i32;

    let co_name = {
        let characters = &mut gs.characters;
        characters[co].data[41] += pts;
        characters[co].points += total_exp;
        characters[co].points_tot += total_exp;
        characters[co].get_name().to_owned()
    };
    gs.do_check_new_level(co);
    do_sayx(
        &gs.map,
        &mut gs.characters,
        &mut gs.outbox,
        cn,
        &format!(
            "Now I'll teach you a bit about life, the world and everything, {}. Thank you for your help!",
            co_name
        ),
    );
    do_character_log(
        &gs.characters,
        &mut gs.outbox,
        co,
        core::types::FontColor::Yellow,
        &format!("You get {} experience points.", total_exp),
    );

    log::info!(
        "Character {} bought {} exps from cityguard ({} pts)",
        co,
        total_exp,
        pts
    );
}

/// Port of `special_answer(int cn, int co, int spec, char* word, int nr)` from `talk.cpp`
///
/// Dispatches special handlers for knowledge entries that have a `special` field.
/// This routes the call to the appropriate `answer_*` handler based on `special`.
///
/// # Arguments
/// * `cn` - NPC speaking
/// * `co` - Player who triggered the knowledge entry
/// * `special` - Special handler identifier
/// * `word` - Original spoken text
/// * `know_idx` - Index of the matched knowledge entry
pub fn special_answer(
    gs: &mut GameState,
    cn: usize,
    co: usize,
    special: i32,
    word: &str,
    know_idx: usize,
) {
    match special {
        HEALTH => answer_health(&gs.map, &mut gs.characters, &mut gs.outbox, cn, co),
        SHOP => answer_shop(&gs.map, &mut gs.characters, &mut gs.outbox, cn, co),
        GREET => answer_greeting(gs, cn, co),
        WHOAMI => answer_whoami(&gs.map, &mut gs.characters, &mut gs.outbox, cn, co),
        WHERE => answer_where(&gs.map, &mut gs.characters, &mut gs.outbox, cn, co),
        STOP => answer_stop(
            &gs.map,
            &mut gs.characters,
            &gs.globals,
            &mut gs.outbox,
            cn,
            co,
        ),
        MOVE => answer_move(&gs.map, &mut gs.characters, &mut gs.outbox, cn, co),
        ATTACK => answer_attack(gs, cn, co, word),
        WAIT => answer_wait(&gs.map, &mut gs.characters, &mut gs.outbox, cn, co),
        FOLLOW => answer_follow(&gs.map, &mut gs.characters, &mut gs.outbox, cn, co),
        TIME => answer_time(
            &gs.map,
            &mut gs.characters,
            &gs.globals,
            &mut gs.outbox,
            cn,
            co,
        ),
        POINTS => answer_points(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            co,
            know_idx,
        ),
        BUYGOLD => answer_buygold(&gs.map, &mut gs.characters, &mut gs.outbox, cn, co),
        BUYHEALTH => answer_buyhealth(gs, cn, co),
        BUYMANA => answer_buymana(gs, cn, co),
        BUYEXP => answer_buyexp(gs, cn, co),
        TRANSFER => answer_transfer(gs, cn, co),
        SPELLINFO => answer_spellinfo(
            &gs.map,
            &gs.items,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            co,
        ),
        QUIET => answer_quiet(
            &gs.map,
            &mut gs.characters,
            &gs.character_templates,
            &mut gs.outbox,
            cn,
            co,
        ),
        _ => {}
    }
}

/// Helper: Port of `str_lower` behavior from `talk.cpp` (utility)
///
/// Returns a lowercase copy of the input string. Used to normalize NPC/player input
/// for matching purposes.
///
/// # Arguments
/// * `s` - Input string
///
/// # Returns
/// Lowercased `String`
fn str_lower(s: &str) -> String {
    s.to_lowercase()
}

/// Helper: checks whether a word is a "fill"/stopword and should be ignored in matching.
///
/// The fillword list contains common words that do not carry semantic meaning in NPC queries.
///
/// # Arguments
/// * `word` - Word to check
///
/// # Returns
/// `true` if the word is a fillword and should be ignored, `false` otherwise
fn is_fillword(word: &str) -> bool {
    const FILLWORDS: &[&str] = &[
        "the", "a", "an", "do", "'", "of", "is", "that", "those", "these", "they", "-", "does",
        "can", "oh", "me", "about", "to", "if", "for",
    ];
    FILLWORDS.contains(&word)
}

/// Helper: normalizes simple synonyms/variants used in player speech.
///
/// Mutates `word` in-place if it matches a known synonym (e.g. numeric shortforms or plural forms)
/// to improve matching against the knowledge base.
///
/// # Arguments
/// * `word` - Word to normalize (modified in-place)
fn replace_synonym(word: &mut String) {
    const SYNONYMS: &[(&str, &str)] = &[
        ("1", "one"),
        ("2", "two"),
        ("3", "three"),
        ("4", "four"),
        ("5", "five"),
        ("6", "six"),
        ("7", "seven"),
        ("8", "eight"),
        ("9", "nine"),
        ("whats", "what"),
        ("which", "what"),
        ("wheres", "where"),
        ("dangers", "danger"),
        ("enemies", "danger"),
        ("enemy", "danger"),
        ("foe", "danger"),
        ("foes", "danger"),
        ("thieves", "thief"),
        ("trouble", "danger"),
        ("laby", "labyrinth"),
        ("rubies", "ruby"),
        ("joes", "joe"),
        ("skeletons", "skeleton"),
        ("templars", "templar"),
        ("outlaws", "outlaw"),
        ("merchants", "merchant"),
        ("hi", "hello"),
        ("hail", "hello"),
        ("greetings", "hello"),
        ("goodbye", "bye"),
        ("whos", "who"),
        ("thanks", "thank"),
        ("mission", "quest"),
        ("starting", "start"),
        ("damors", "damor"),
        ("jamils", "jamil"),
        ("sirjans", "sirjan"),
        ("point", "place"),
        ("1st", "first"),
        ("2nd", "second"),
        ("3rd", "third"),
        ("limitations", "limitation"),
        ("limits", "limitation"),
        ("limit", "limitation"),
        ("quit", "exit"),
        ("leave", "exit"),
        ("ratlings", "ratling"),
        ("eyes", "eye"),
        ("helmet", "helm"),
        ("shadows", "shadow"),
        ("poems", "poem"),
    ];

    for (from, to) in SYNONYMS {
        if word == from {
            *word = to.to_string();
            return;
        }
    }
}

/// Port of `npc_hear(int cn, int co, char* text)` from `talk.cpp`
///
/// Main NPC conversation handler. Parses `text`, normalizes words, matches against the NPC's
/// knowledge base (`KNOW` entries) and either speaks a predefined answer or dispatches a
/// special handler. Key behaviors:
/// - Supports punctuation-based tokens (! ? $) and fillword/synonym normalization
/// - Determines confidence of a match and only answers if the confidence and talk level permit
/// - Handles a special stop keyword and enemy checks
///
/// # Arguments
/// * `cn` - NPC character
/// * `co` - Player who spoke to the NPC
/// * `text` - Text that the player spoke
pub fn npc_hear(gs: &mut GameState, cn: usize, co: usize, text: &str) {
    // A stop phrase calls the NPC off its fight; YAML replaces legacy slots 6 and 7.
    let stop =
        match crate::npc_speech::speech(gs.characters[cn].temp).and_then(|s| s.stop_reply(text)) {
            Some(reply) => reply.map(|reply| {
                reply
                    .replace("{npc}", gs.characters[cn].get_name())
                    .replace("{player}", gs.characters[co].get_name())
            }),
            None => {
                let keyword = c_string_to_str(&gs.characters[cn].text[6]);
                (!keyword.is_empty() && text.eq_ignore_ascii_case(keyword))
                    .then(|| c_string_to_str(&gs.characters[cn].text[7]).to_owned())
            }
        };

    if let Some(response) = stop {
        for n in 80..92 {
            gs.characters[cn].data[n] = 0;
        }
        gs.characters[cn].attack_cn = 0;
        gs.characters[cn].goto_x = 0;
        gs.characters[cn].goto_y = 0;
        gs.characters[cn].misc_action = 0;
        gs.characters[cn].data[78] = 0;
        gs.characters[cn].data[27] = gs.globals.ticker;

        if !response.is_empty() {
            do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, &response);
        }
        return;
    }

    // Don't talk to enemies
    if obey(&gs.characters, cn, co) == 0 {
        let mut is_enemy = false;
        {
            for n in 80..92 {
                if (gs.characters[cn].data[n] & 0xffff) == co as i32 {
                    is_enemy = true;
                    break;
                }
            }
        }

        if is_enemy {
            return;
        }
    }

    // Parse the text into words
    let mut words: Vec<String> = Vec::new();
    let mut exclam = 0;
    let mut question = 0;
    let mut name_mentioned = false;

    let text_lower = str_lower(text);
    let npc_name_lower = str_lower(gs.characters[cn].get_name());

    for c in text.chars() {
        if c == '!' {
            exclam += 1;
        } else if c == '?' {
            question += 1;
        }
    }

    let mut current_word = String::new();
    let text_lower_str = text_lower.clone();
    for c in text_lower_str.chars() {
        if c.is_alphanumeric() || c.is_whitespace() {
            if c.is_whitespace() {
                if !current_word.is_empty() {
                    if is_fillword(&current_word) {
                        // Skip fillwords
                    } else if current_word == npc_name_lower {
                        name_mentioned = true;
                    } else {
                        words.push(current_word.clone());
                    }
                    current_word.clear();
                }
            } else if current_word.len() < 39 {
                current_word.push(c);
            }
        }
    }

    if !current_word.is_empty() {
        if is_fillword(&current_word) {
            // Skip fillwords
        } else if current_word == npc_name_lower {
            name_mentioned = true;
        } else {
            words.push(current_word);
        }
    }

    // Replace synonyms
    for word in &mut words {
        replace_synonym(word);
    }

    // Find best matching knowledge entry
    let mut best_conf = 0;
    let mut best_nr = None;

    let npc_knowledge = gs.characters[cn].data[68];
    let npc_area = gs.characters[cn].data[72];
    let npc_temp = gs.characters[cn].temp;

    for (idx, know_entry) in KNOW.iter().enumerate() {
        // Check if NPC has the required knowledge, area, and temp
        if npc_knowledge >= know_entry.value
            && (npc_area == know_entry.area || npc_area == AR_ALL || know_entry.area == AR_GENERAL)
            && (know_entry.temp == 0 || know_entry.temp == i32::from(npc_temp))
        {
            let mut hit = 0;
            let mut miss = 0;
            let mut got_word = vec![false; words.len()];

            for keyword in &know_entry.word {
                if keyword.is_empty() {
                    break;
                }

                if keyword.len() == 1 {
                    let found = match *keyword {
                        "?" => question > 0,
                        "!" => exclam > 0,
                        "$" => name_mentioned,
                        _ => false,
                    };
                    if found {
                        hit += 1;
                    } else {
                        miss += 1;
                    }
                } else {
                    let (miss_cost, hit_cost) = match keyword.chars().next() {
                        Some('?') => (1, 1),
                        Some('!') => (5, 2),
                        _ => (0, 0),
                    };

                    let keyword_stripped = if keyword.starts_with('!') || keyword.starts_with('?') {
                        &keyword[1..]
                    } else {
                        keyword
                    };

                    let mut found = false;
                    for (word_idx, word) in words.iter().enumerate() {
                        if word == keyword_stripped {
                            got_word[word_idx] = true;
                            found = true;
                            break;
                        }
                    }

                    if found {
                        hit += hit_cost;
                    } else {
                        miss += miss_cost;
                    }
                }
            }

            // Count ungot words as misses
            for got in got_word {
                if got {
                    hit += 1;
                } else {
                    miss += 1;
                }
            }

            let conf = hit - miss;
            if conf > best_conf {
                best_conf = conf;
                best_nr = Some(idx);
            }
        }
    }

    // Determine if NPC should talk
    let talk_level = gs.characters[cn].data[core::constants::CHD_TALKATIVE]
        + if name_mentioned { 1 } else { 0 }
        + if obey(&gs.characters, cn, co) != 0 {
            20
        } else {
            0
        };

    if talk_level > 0 && best_conf > 0 {
        if let Some(nr) = best_nr {
            let know_entry = &KNOW[nr];

            if know_entry.special == 0 {
                let answer = know_entry
                    .answer
                    .replace("%s", gs.characters[co].get_name());
                do_sayx(&gs.map, &mut gs.characters, &mut gs.outbox, cn, &answer);

                log::info!("Character {} answered \"{}\" with \"{}\"", cn, text, answer);
            } else {
                special_answer(gs, cn, co, know_entry.special, text, nr);
                log::info!(
                    "Character {} answered \"{}\" with special {}",
                    cn,
                    text,
                    know_entry.special
                );
            }
        }
    } else if name_mentioned && talk_level > 0 {
        do_sayx(
            &gs.map,
            &mut gs.characters,
            &mut gs.outbox,
            cn,
            "I don't know about that.",
        );
    }

    if best_conf <= 0 && talk_level > 0 {
        log::debug!("Character {} could not answer \"{}\"", cn, text);
    }
}
