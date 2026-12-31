package boss

import (
	"encoding/json"
	"fmt"
	"math"
	"math/rand/v2"
	"strings"
	"sync"
)

// Mirror EMPLOYEE_NAMES in crates/waku-boss/src/boss.rs. The process owns
// one shuffle. Only the cursor is persisted across restarts.
const employeeNamePool = `
Alden Ansel Blythe Celia Dorian Edith Elin Emery Estelle Flora Galen Hugo Ida Inez Ivo Leander
Lenora Linus Lucian Maren Mavis Milo Nell Orson Otis Petra Rhea Rosalind Rufus Selma Soren Sylvie
Thalia Thea Tobin Vera Willa Cleo Ada Ambrose Abigail Adelaide Agnes Alma Amara Amos Arthur Astrid
Beatrice Beckett Benedict Bernadette Calder Calliope Cassian Cecily Clementine Conrad Cordelia
Cosima Desmond Dorothea Eleanor Elias Eliza Emmeline Ephraim Etta Evelyn Felix Fern Finch Florence
Frances Frederick Genevieve Georgia Greta Gwendolyn Harriet Hazel Heath Henrietta Isadora Isidore
Jasper Josephine Julian Juniper Lavinia Lazarus Lillian Lottie Louisa Magnus Matilda Maude Maxwell
Mirabel Nico Nina Noel Octavia Opal Oscar Penelope Percival Phoebe Quentin Quincy Ramona Reuben
Rowan Sabine Silas Simone Sterling Tamsin Theodore Ulysses Valentina Victor Viola Vivian Wallace
Wilfred Winifred Xanthe Yvette Zelda Zinnia Aurelia Basil Cyrus Delphine Evander Felicity Gideon
Hollis Imogen Juno Kit Lydia Marcel Nadia Odette Peregrine Romy Sasha Tilda Una Violet Wesley Yara
Zachary Alistair Briony Cora Daphne Edmund Freya Graham Iris Jonah Kieran Margot Nora Rafael Stella
Thomas Wren Ari Bram Caspian Della Esme Faye Harlan Ivolette Lyle Mina Niles Rory Agatha Albert
Alfred Althea Amalia Anton Antonia Arlo Aubrey Augustine Barnaby Bernice Bertram Blanche Bramwell
Bridget Bruno Caleb Camille Carina Cedric Celeste Chester Clara Clarence Claude Colette Cornelius
Cressida Dahlia Damian Dashiell Deborah Declan Delia Dinah Dominic Doris Duncan Edgar Edwina Eileen
Eliot Eloise Elsa Elsie Emilia Emmett Enid Enzo Ernest Esther Ethel Eudora Eunice Ezra Ferdinand
Fletcher Florian Francesca Franklin Frida Gabriel Gemma Geoffrey Gerald Gilbert Gloria Gordon
Gregory Guinevere Gus Hannah Harold Harvey Hector Helena Herbert Herman Hester Horace Howard
Ignatius Ilse Ingrid Ira Irene Irving Isaac Ivan Jacques Jerome Joan Jocelyn Judith Kathleen Kenneth
Klaus Lambert Laurence Leah Leon Leonard Leopold Lester Lionel Lorena Lucille Luther Maeve Malcolm
Margaret Marian Marina Marjorie Marlene Martin Matthias Mercy Millicent Minerva Miriam Morris Muriel
Myrtle Nadine Nathaniel Nelson Nicola Nikolai Norma Obadiah Odessa Olive Oliver Olympia Omar Orville
Oswald Otto Owen Pablo Palmer Patience Patrick Paul Pearl Philippa Phineas Phyllis Porter Prudence
Randall Raphael Raymond Rebecca Regina Rex Rhett Rita Roland Rosamund Rose Rosemary Ross Roxana
Rudolph Russell Ruth Sadie Salvador Samson Samuel Sebastian Seraphina Seymour Shirley Sibyl Sidney
Solomon Sonia Stanley Susannah Sven Tabitha Tamara Tatiana Tessa Thaddeus Theodora Theresa Trudy
Ursula Upton Valentine Vanessa Vernon Veronica Vincent Virgil Virginia Walter Wendell Wilbur
Wilhelmina Winslow Wolfgang Woodrow Xavier Yolanda Yusuf Yvonne Zadie Zane Zora
`

var shuffledNames = sync.OnceValue(func() []string {
	names := strings.Fields(employeeNamePool)
	rand.Shuffle(len(names), func(i, j int) { names[i], names[j] = names[j], names[i] })
	return names
})

type EmployeeIdentity struct {
	ID          string `json:"id"`
	Name        string `json:"name"`
	AvatarSeed  string `json:"avatarSeed"`
	AvatarStyle string `json:"avatarStyle"`
}

func NextEmployeeIdentity(raw json.RawMessage, id string) (EmployeeIdentity, uint64, error) {
	var state struct {
		NameCursor uint64
		Identity   EmployeeIdentity
		Counsel    struct{ Identity EmployeeIdentity }
		Employees  []struct{ Identity EmployeeIdentity }
	}
	if err := json.Unmarshal(raw, &state); err != nil {
		return EmployeeIdentity{}, 0, err
	}
	used := []string{state.Identity.Name, state.Counsel.Identity.Name}
	for _, employee := range state.Employees {
		used = append(used, employee.Identity.Name)
	}
	name, cursor := chooseEmployeeName(shuffledNames(), used, state.NameCursor)
	style := state.Identity.AvatarStyle
	if style == "" {
		style = "diceBear"
	}
	return EmployeeIdentity{ID: id, Name: name, AvatarSeed: id, AvatarStyle: style}, cursor, nil
}

func chooseEmployeeName(names, used []string, cursor uint64) (string, uint64) {
	taken := make(map[string]bool, len(used))
	initials := map[byte]bool{}
	for _, name := range used {
		name = strings.ToLower(strings.TrimSpace(name))
		if name != "" {
			taken[name] = true
			initials[name[0]] = true
		}
	}
	advance := func(n uint64) uint64 {
		if n > math.MaxUint64-cursor {
			return math.MaxUint64
		}
		return cursor + n
	}
	start := int(cursor % uint64(len(names)))
	for _, preferNew := range []bool{true, false} {
		for step := range names {
			candidate := names[(start+step)%len(names)]
			key := strings.ToLower(candidate)
			if !taken[key] && (!preferNew || !initials[key[0]]) {
				return candidate, advance(uint64(step + 1))
			}
		}
	}
	base := names[start]
	var hash byte
	for i := range len(base) {
		hash = hash*31 + base[i]
	}
	for i := range 26 {
		candidate := fmt.Sprintf("%s %c.", base, 'A'+(int(hash)%26+i)%26)
		if !taken[strings.ToLower(candidate)] {
			return candidate, advance(1)
		}
	}
	for i := 27; ; i++ {
		suffix := ""
		for n := i; n > 0; n = (n - 1) / 26 {
			suffix = string(rune('A'+(n-1)%26)) + suffix
		}
		candidate := base + " " + suffix + "."
		if !taken[strings.ToLower(candidate)] {
			return candidate, advance(1)
		}
	}
}
