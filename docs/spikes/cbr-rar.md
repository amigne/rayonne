# Spike — lecture des bandes dessinées CBR (archives RAR)

_Statut : étudié, décision prise — implémentation différée derrière une
feature optionnelle._

## Problème

Les fichiers CBZ (ZIP d'images) sont déjà lisibles en ligne (dézippage via
`zip`, pagination dans le lecteur web). Les CBR sont le même principe mais
compressés en **RAR**, format propriétaire. Il faut décider si et comment
Rayonne lit les CBR en ligne, sans fragiliser la compilation ni la CI.

## Options évaluées

| Option | Dépendance | Portabilité / CI | RAR5 | Remarque |
|---|---|---|---|---|
| Crate `unrar` (0.5.8) | source unRAR **vendu**, lié statiquement via `cc` | bonne — un compilateur C++ suffit, pas de lib système | oui (RAR4 + RAR5) | wrapper de la lib officielle rarlab |
| `compress-tools` (libarchive) | **libarchive système** | fragile — paquet natif à installer sur chaque runner/image | oui | plus lourd à déployer |
| `rars` (pur Rust) | aucune | excellente | partiel | réimplémentation, non alignée sur unrar CLI, couverture incomplète |
| Conversion CBR→CBZ à l'upload | idem `unrar` au moment de l'import | n'impacte pas le chemin de lecture | oui | le stockage ne garde que du CBZ, lecture déjà en place |

## Décision

1. **Techniquement faisable sans dépendance système** : le crate `unrar`
   embarque le source unRAR et se compile avec le seul toolchain C++ déjà
   présent en CI. C'est l'option retenue le jour où l'on implémente.
2. **Implémentation derrière une feature Cargo optionnelle `cbr`** (désactivée
   par défaut). La compilation et la CI par défaut restent sans code tiers RAR.
3. **Stratégie de lecture** : à l'ouverture d'un CBR, le serveur décompresse en
   mémoire via `unrar`, trie les images et expose la même interface que le
   CBZ (liste d'images paginée) ; le lecteur web est déjà prêt (même code que
   CBZ, reprise de position par planche). Pas de conversion destructive du
   fichier stocké.
4. En attendant, le CBR reste **téléchargeable** mais marqué « non lisible en
   ligne » dans le lecteur (comportement actuel : seuls EPUB/PDF/CBZ sont
   lisibles).

## Point de licence (à valider)

Le source unRAR est distribué sous une licence **non libre** : elle autorise la
redistribution et la décompression, mais interdit d'en réutiliser le code pour
recréer l'algorithme de compression RAR. Rayonne étant sous **AGPL-3.0**,
embarquer ce source demande une clause d'exception de licence (comme le font
d'autres projets libres qui intègrent unRAR). **À trancher par le mainteneur**
avant d'activer la feature : soit exception de licence documentée, soit s'en
tenir à une solution pur-Rust (couverture RAR partielle), soit conversion
externe hors du dépôt.

## Esquisse d'implémentation (différée)

```toml
# Cargo.toml
[features]
cbr = ["dep:unrar"]

[dependencies]
unrar = { version = "0.5", optional = true }
```

```rust
// metadata/lecture : derrière #[cfg(feature = "cbr")]
// 1. écrire les octets déchiffrés dans un fichier temporaire (unrar lit un chemin)
// 2. unrar::Archive::new(path).open_for_processing() -> itérer les entrées
// 3. ne garder que les images, trier par nom, renvoyer la liste (comme CBZ)
```

## Plan de test (le jour de l'implémentation)

- Un CBR de test (3 images) → lecture en ligne : 3 planches, navigation,
  reprise de position par planche.
- CBR chiffré sur disque (aucune image en clair).
- Build par défaut **sans** la feature : aucune dépendance RAR tirée.
- Build `--features cbr` : compile avec le seul compilateur C++.
