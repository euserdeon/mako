//! The cities the world clock offers, each with the platform's name for its time zone, and
//! the search that finds them by name or country in either language. The other languages
//! show the English names.

use crate::Language;

/// A city of the world clock. `zone` is the Windows time zone's key name; a world clock keeps
/// the city by its English name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct City {
    pub name_en: &'static str,
    pub name_pt: &'static str,
    pub country_en: &'static str,
    pub country_pt: &'static str,
    pub zone: &'static str,
}

impl City {
    pub const fn name(&self, lang: Language) -> &'static str {
        match lang {
            Language::PtBr => self.name_pt,
            _ => self.name_en,
        }
    }

    pub const fn country(&self, lang: Language) -> &'static str {
        match lang {
            Language::PtBr => self.country_pt,
            _ => self.country_en,
        }
    }
}

const fn city(
    name_en: &'static str,
    name_pt: &'static str,
    country_en: &'static str,
    country_pt: &'static str,
    zone: &'static str,
) -> City {
    City {
        name_en,
        name_pt,
        country_en,
        country_pt,
        zone,
    }
}

const BR: (&str, &str) = ("Brazil", "Brasil");
const US: (&str, &str) = ("United States", "Estados Unidos");
const BRASILIA: &str = "E. South America Standard Time";
const EASTERN: &str = "Eastern Standard Time";
const CENTRAL: &str = "Central Standard Time";
const PACIFIC: &str = "Pacific Standard Time";
const W_EUROPE: &str = "W. Europe Standard Time";
const ROMANCE: &str = "Romance Standard Time";

/// Every city on offer.
pub const CITIES: &[City] = &[
    city("São Paulo", "São Paulo", BR.0, BR.1, BRASILIA),
    city("Rio de Janeiro", "Rio de Janeiro", BR.0, BR.1, BRASILIA),
    city("Brasília", "Brasília", BR.0, BR.1, BRASILIA),
    city("Belo Horizonte", "Belo Horizonte", BR.0, BR.1, BRASILIA),
    city("Curitiba", "Curitiba", BR.0, BR.1, BRASILIA),
    city("Porto Alegre", "Porto Alegre", BR.0, BR.1, BRASILIA),
    city("Florianópolis", "Florianópolis", BR.0, BR.1, BRASILIA),
    city("Salvador", "Salvador", BR.0, BR.1, "Bahia Standard Time"),
    city("Recife", "Recife", BR.0, BR.1, "SA Eastern Standard Time"),
    city(
        "Fortaleza",
        "Fortaleza",
        BR.0,
        BR.1,
        "SA Eastern Standard Time",
    ),
    city("Belém", "Belém", BR.0, BR.1, "SA Eastern Standard Time"),
    city("Manaus", "Manaus", BR.0, BR.1, "SA Western Standard Time"),
    city(
        "Cuiabá",
        "Cuiabá",
        BR.0,
        BR.1,
        "Central Brazilian Standard Time",
    ),
    city(
        "Rio Branco",
        "Rio Branco",
        BR.0,
        BR.1,
        "SA Pacific Standard Time",
    ),
    city(
        "Fernando de Noronha",
        "Fernando de Noronha",
        BR.0,
        BR.1,
        "UTC-02",
    ),
    city(
        "Lisbon",
        "Lisboa",
        "Portugal",
        "Portugal",
        "GMT Standard Time",
    ),
    city(
        "Porto",
        "Porto",
        "Portugal",
        "Portugal",
        "GMT Standard Time",
    ),
    city("New York", "Nova York", US.0, US.1, EASTERN),
    city("Washington, D.C.", "Washington, D.C.", US.0, US.1, EASTERN),
    city("Miami", "Miami", US.0, US.1, EASTERN),
    city("Boston", "Boston", US.0, US.1, EASTERN),
    city("Orlando", "Orlando", US.0, US.1, EASTERN),
    city("Chicago", "Chicago", US.0, US.1, CENTRAL),
    city("Houston", "Houston", US.0, US.1, CENTRAL),
    city("Dallas", "Dallas", US.0, US.1, CENTRAL),
    city("Denver", "Denver", US.0, US.1, "Mountain Standard Time"),
    city(
        "Phoenix",
        "Phoenix",
        US.0,
        US.1,
        "US Mountain Standard Time",
    ),
    city("Los Angeles", "Los Angeles", US.0, US.1, PACIFIC),
    city("San Francisco", "São Francisco", US.0, US.1, PACIFIC),
    city("Seattle", "Seattle", US.0, US.1, PACIFIC),
    city("Las Vegas", "Las Vegas", US.0, US.1, PACIFIC),
    city(
        "Anchorage",
        "Anchorage",
        US.0,
        US.1,
        "Alaskan Standard Time",
    ),
    city("Honolulu", "Honolulu", US.0, US.1, "Hawaiian Standard Time"),
    city("Toronto", "Toronto", "Canada", "Canadá", EASTERN),
    city("Montreal", "Montreal", "Canada", "Canadá", EASTERN),
    city("Vancouver", "Vancouver", "Canada", "Canadá", PACIFIC),
    city(
        "Halifax",
        "Halifax",
        "Canada",
        "Canadá",
        "Atlantic Standard Time",
    ),
    city(
        "St. John's",
        "St. John's",
        "Canada",
        "Canadá",
        "Newfoundland Standard Time",
    ),
    city(
        "Mexico City",
        "Cidade do México",
        "Mexico",
        "México",
        "Central Standard Time (Mexico)",
    ),
    city(
        "Cancún",
        "Cancún",
        "Mexico",
        "México",
        "Eastern Standard Time (Mexico)",
    ),
    city(
        "Tijuana",
        "Tijuana",
        "Mexico",
        "México",
        "Pacific Standard Time (Mexico)",
    ),
    city("Havana", "Havana", "Cuba", "Cuba", "Cuba Standard Time"),
    city(
        "Guatemala City",
        "Cidade da Guatemala",
        "Guatemala",
        "Guatemala",
        "Central America Standard Time",
    ),
    city(
        "San José",
        "San José",
        "Costa Rica",
        "Costa Rica",
        "Central America Standard Time",
    ),
    city(
        "Panama City",
        "Cidade do Panamá",
        "Panama",
        "Panamá",
        "SA Pacific Standard Time",
    ),
    city(
        "San Juan",
        "San Juan",
        "Puerto Rico",
        "Porto Rico",
        "SA Western Standard Time",
    ),
    city(
        "Santo Domingo",
        "Santo Domingo",
        "Dominican Republic",
        "República Dominicana",
        "SA Western Standard Time",
    ),
    city(
        "Bogotá",
        "Bogotá",
        "Colombia",
        "Colômbia",
        "SA Pacific Standard Time",
    ),
    city("Lima", "Lima", "Peru", "Peru", "SA Pacific Standard Time"),
    city(
        "Quito",
        "Quito",
        "Ecuador",
        "Equador",
        "SA Pacific Standard Time",
    ),
    city(
        "Caracas",
        "Caracas",
        "Venezuela",
        "Venezuela",
        "Venezuela Standard Time",
    ),
    city(
        "La Paz",
        "La Paz",
        "Bolivia",
        "Bolívia",
        "SA Western Standard Time",
    ),
    city(
        "Santiago",
        "Santiago",
        "Chile",
        "Chile",
        "Pacific SA Standard Time",
    ),
    city(
        "Buenos Aires",
        "Buenos Aires",
        "Argentina",
        "Argentina",
        "Argentina Standard Time",
    ),
    city(
        "Montevideo",
        "Montevidéu",
        "Uruguay",
        "Uruguai",
        "Montevideo Standard Time",
    ),
    city(
        "Asunción",
        "Assunção",
        "Paraguay",
        "Paraguai",
        "Paraguay Standard Time",
    ),
    city(
        "Nuuk",
        "Nuuk",
        "Greenland",
        "Groenlândia",
        "Greenland Standard Time",
    ),
    city(
        "London",
        "Londres",
        "United Kingdom",
        "Reino Unido",
        "GMT Standard Time",
    ),
    city(
        "Dublin",
        "Dublin",
        "Ireland",
        "Irlanda",
        "GMT Standard Time",
    ),
    city(
        "Reykjavík",
        "Reykjavík",
        "Iceland",
        "Islândia",
        "Greenwich Standard Time",
    ),
    city("Paris", "Paris", "France", "França", ROMANCE),
    city("Madrid", "Madri", "Spain", "Espanha", ROMANCE),
    city("Barcelona", "Barcelona", "Spain", "Espanha", ROMANCE),
    city("Brussels", "Bruxelas", "Belgium", "Bélgica", ROMANCE),
    city("Copenhagen", "Copenhague", "Denmark", "Dinamarca", ROMANCE),
    city(
        "Amsterdam",
        "Amsterdã",
        "Netherlands",
        "Países Baixos",
        W_EUROPE,
    ),
    city("Berlin", "Berlim", "Germany", "Alemanha", W_EUROPE),
    city("Munich", "Munique", "Germany", "Alemanha", W_EUROPE),
    city("Rome", "Roma", "Italy", "Itália", W_EUROPE),
    city("Milan", "Milão", "Italy", "Itália", W_EUROPE),
    city("Vienna", "Viena", "Austria", "Áustria", W_EUROPE),
    city("Zurich", "Zurique", "Switzerland", "Suíça", W_EUROPE),
    city("Geneva", "Genebra", "Switzerland", "Suíça", W_EUROPE),
    city("Stockholm", "Estocolmo", "Sweden", "Suécia", W_EUROPE),
    city("Oslo", "Oslo", "Norway", "Noruega", W_EUROPE),
    city(
        "Prague",
        "Praga",
        "Czechia",
        "Tchéquia",
        "Central Europe Standard Time",
    ),
    city(
        "Budapest",
        "Budapeste",
        "Hungary",
        "Hungria",
        "Central Europe Standard Time",
    ),
    city(
        "Warsaw",
        "Varsóvia",
        "Poland",
        "Polônia",
        "Central European Standard Time",
    ),
    city("Athens", "Atenas", "Greece", "Grécia", "GTB Standard Time"),
    city(
        "Bucharest",
        "Bucareste",
        "Romania",
        "Romênia",
        "GTB Standard Time",
    ),
    city(
        "Helsinki",
        "Helsinque",
        "Finland",
        "Finlândia",
        "FLE Standard Time",
    ),
    city("Kyiv", "Kiev", "Ukraine", "Ucrânia", "FLE Standard Time"),
    city(
        "Istanbul",
        "Istambul",
        "Turkey",
        "Turquia",
        "Turkey Standard Time",
    ),
    city(
        "Moscow",
        "Moscou",
        "Russia",
        "Rússia",
        "Russian Standard Time",
    ),
    city("Cairo", "Cairo", "Egypt", "Egito", "Egypt Standard Time"),
    city(
        "Casablanca",
        "Casablanca",
        "Morocco",
        "Marrocos",
        "Morocco Standard Time",
    ),
    city("Accra", "Acra", "Ghana", "Gana", "Greenwich Standard Time"),
    city(
        "Lagos",
        "Lagos",
        "Nigeria",
        "Nigéria",
        "W. Central Africa Standard Time",
    ),
    city(
        "Luanda",
        "Luanda",
        "Angola",
        "Angola",
        "W. Central Africa Standard Time",
    ),
    city(
        "Nairobi",
        "Nairóbi",
        "Kenya",
        "Quênia",
        "E. Africa Standard Time",
    ),
    city(
        "Johannesburg",
        "Joanesburgo",
        "South Africa",
        "África do Sul",
        "South Africa Standard Time",
    ),
    city(
        "Cape Town",
        "Cidade do Cabo",
        "South Africa",
        "África do Sul",
        "South Africa Standard Time",
    ),
    city(
        "Maputo",
        "Maputo",
        "Mozambique",
        "Moçambique",
        "South Africa Standard Time",
    ),
    city(
        "Praia",
        "Praia",
        "Cape Verde",
        "Cabo Verde",
        "Cape Verde Standard Time",
    ),
    city(
        "Jerusalem",
        "Jerusalém",
        "Israel",
        "Israel",
        "Israel Standard Time",
    ),
    city(
        "Tel Aviv",
        "Tel Aviv",
        "Israel",
        "Israel",
        "Israel Standard Time",
    ),
    city(
        "Dubai",
        "Dubai",
        "United Arab Emirates",
        "Emirados Árabes Unidos",
        "Arabian Standard Time",
    ),
    city("Doha", "Doha", "Qatar", "Catar", "Arab Standard Time"),
    city(
        "Riyadh",
        "Riad",
        "Saudi Arabia",
        "Arábia Saudita",
        "Arab Standard Time",
    ),
    city("Tehran", "Teerã", "Iran", "Irã", "Iran Standard Time"),
    city(
        "Karachi",
        "Karachi",
        "Pakistan",
        "Paquistão",
        "Pakistan Standard Time",
    ),
    city(
        "New Delhi",
        "Nova Délhi",
        "India",
        "Índia",
        "India Standard Time",
    ),
    city("Mumbai", "Mumbai", "India", "Índia", "India Standard Time"),
    city(
        "Bangalore",
        "Bangalore",
        "India",
        "Índia",
        "India Standard Time",
    ),
    city(
        "Kathmandu",
        "Catmandu",
        "Nepal",
        "Nepal",
        "Nepal Standard Time",
    ),
    city(
        "Dhaka",
        "Daca",
        "Bangladesh",
        "Bangladesh",
        "Bangladesh Standard Time",
    ),
    city(
        "Bangkok",
        "Bangcoc",
        "Thailand",
        "Tailândia",
        "SE Asia Standard Time",
    ),
    city(
        "Jakarta",
        "Jacarta",
        "Indonesia",
        "Indonésia",
        "SE Asia Standard Time",
    ),
    city(
        "Hanoi",
        "Hanói",
        "Vietnam",
        "Vietnã",
        "SE Asia Standard Time",
    ),
    city(
        "Singapore",
        "Singapura",
        "Singapore",
        "Singapura",
        "Singapore Standard Time",
    ),
    city(
        "Kuala Lumpur",
        "Kuala Lumpur",
        "Malaysia",
        "Malásia",
        "Singapore Standard Time",
    ),
    city(
        "Manila",
        "Manila",
        "Philippines",
        "Filipinas",
        "Singapore Standard Time",
    ),
    city(
        "Hong Kong",
        "Hong Kong",
        "China",
        "China",
        "China Standard Time",
    ),
    city("Beijing", "Pequim", "China", "China", "China Standard Time"),
    city(
        "Shanghai",
        "Xangai",
        "China",
        "China",
        "China Standard Time",
    ),
    city(
        "Taipei",
        "Taipé",
        "Taiwan",
        "Taiwan",
        "Taipei Standard Time",
    ),
    city(
        "Seoul",
        "Seul",
        "South Korea",
        "Coreia do Sul",
        "Korea Standard Time",
    ),
    city("Tokyo", "Tóquio", "Japan", "Japão", "Tokyo Standard Time"),
    city("Osaka", "Osaka", "Japan", "Japão", "Tokyo Standard Time"),
    city(
        "Sydney",
        "Sydney",
        "Australia",
        "Austrália",
        "AUS Eastern Standard Time",
    ),
    city(
        "Melbourne",
        "Melbourne",
        "Australia",
        "Austrália",
        "AUS Eastern Standard Time",
    ),
    city(
        "Brisbane",
        "Brisbane",
        "Australia",
        "Austrália",
        "E. Australia Standard Time",
    ),
    city(
        "Adelaide",
        "Adelaide",
        "Australia",
        "Austrália",
        "Cen. Australia Standard Time",
    ),
    city(
        "Perth",
        "Perth",
        "Australia",
        "Austrália",
        "W. Australia Standard Time",
    ),
    city(
        "Auckland",
        "Auckland",
        "New Zealand",
        "Nova Zelândia",
        "New Zealand Standard Time",
    ),
    city(
        "UTC",
        "UTC",
        "Coordinated Universal Time",
        "Tempo Universal Coordenado",
        "UTC",
    ),
];

/// Cities known all over, by their English names, for what is shown before any was chosen.
pub const SAMPLE_CITIES: [&str; 4] = ["New York", "London", "Tokyo", "Paris"];
/// And one for its weather.
pub const SAMPLE_WEATHER_CITY: &str = "Rio de Janeiro";

/// The city a world clock keeps, by its English name.
pub fn find_city(name_en: &str) -> Option<&'static City> {
    CITIES.iter().find(|city| city.name_en == name_en)
}

/// Lower case, without accents: what search compares.
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|ch| match ch {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            ch => ch,
        })
        .collect()
}

/// How well `name` answers `query` (both folded): from its start, from a word's start, or
/// anywhere in it.
fn rank(name: &str, query: &str) -> Option<u8> {
    if name.starts_with(query) {
        Some(0)
    } else if name
        .split(|ch: char| !ch.is_alphanumeric())
        .any(|word| word.starts_with(query))
    {
        Some(1)
    } else if name.contains(query) {
        Some(3)
    } else {
        None
    }
}

/// The cities whose name (in either language) or country answers `query`, best first and
/// then alphabetically by their name in `lang`. Every city, alphabetically, for no query.
pub fn search_cities(query: &str, lang: Language) -> Vec<&'static City> {
    let query = fold(query.trim());
    let mut found: Vec<(u8, String, &'static City)> = CITIES
        .iter()
        .filter_map(|city| {
            let shown = fold(city.name(lang));
            let score = if query.is_empty() {
                Some(0)
            } else {
                let other = fold(match lang {
                    Language::PtBr => city.name_en,
                    _ => city.name_pt,
                });
                [
                    rank(&shown, &query),
                    rank(&other, &query).map(|score| score + 1),
                    rank(&fold(city.country(lang)), &query).map(|score| score + 2),
                ]
                .into_iter()
                .flatten()
                .min()
            };
            score.map(|score| (score, shown, city))
        })
        .collect();
    found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    found.into_iter().map(|(_, _, city)| city).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_city_has_names_a_zone_and_one_entry() {
        for (index, city) in CITIES.iter().enumerate() {
            assert!(!city.name_en.is_empty() && !city.name_pt.is_empty());
            assert!(!city.zone.is_empty(), "{}", city.name_en);
            assert!(
                CITIES[..index]
                    .iter()
                    .all(|other| other.name_en != city.name_en),
                "{} twice",
                city.name_en
            );
        }
        assert_eq!(find_city("Tokyo").unwrap().name_pt, "Tóquio");
        assert!(find_city("Atlantis").is_none());
        assert!(SAMPLE_CITIES.iter().chain([&SAMPLE_WEATHER_CITY]).all(|name| find_city(name).is_some()));
    }

    #[test]
    fn search_ignores_case_and_accents_and_ranks_the_start_of_a_name_first() {
        let names = |query: &str, lang: Language| -> Vec<&str> {
            search_cities(query, lang)
                .into_iter()
                .map(|city| city.name(lang))
                .collect()
        };
        assert_eq!(names("toquio", Language::PtBr), ["Tóquio"]);
        assert_eq!(names("TOKYO", Language::PtBr), ["Tóquio"]);
        assert_eq!(
            names("sao", Language::PtBr)[..2],
            ["São Francisco", "São Paulo"]
        );
        // A word inside the name: "Paulo" finds São Paulo.
        assert!(names("paulo", Language::PtBr).contains(&"São Paulo"));
        // By country, after the names.
        let japan = names("japão", Language::PtBr);
        assert_eq!(japan, ["Osaka", "Tóquio"]);
        let new = names("new", Language::EnUs);
        assert_eq!(new[..2], ["New Delhi", "New York"]);
        assert!(names("zzz", Language::EnUs).is_empty());
        // No query lists everything, alphabetically.
        let all = names("", Language::PtBr);
        assert_eq!(all.len(), CITIES.len());
        assert_eq!(all[0], "Acra");
    }
}
