# Télécharger et exporter

- [Un livre](#un-livre)
- [Une bibliothèque entière](#une-bibliothèque-entière)
- [Vos annotations et vos notes](#vos-annotations-et-vos-notes)

## Un livre

**Télécharger**, à côté de chaque format sur la fiche d'un livre, enregistre le fichier. Ce
bouton n'apparaît que si vous avez le droit de télécharger dans cette bibliothèque.

## Une bibliothèque entière

Il faut en être administrateur.

1. Choisissez **Exporter** dans **Gérer**, puis **Télécharger**.
2. Attendez la fin du téléchargement, sans le mettre en pause ni vous déconnecter, ce qui
   l'arrête. Il s'arrête aussi si la connexion reçoit moins de 32 Mo en dix minutes. S'il
   s'arrête, il faut recommencer : la fenêtre dit si c'était trop lent. Si rien ne démarre, autorisez
   les téléchargements dans votre navigateur, puis choisissez **Réessayer**.
3. Décompressez l'archive ZIP.
4. Dans Calibre, ouvrez le menu des bibliothèques, puis *Changer/créer une
   bibliothèque*, et désignez le dossier décompressé.

L'archive contient les livres, les couvertures et les métadonnées, mais pas les livres de
la corbeille, ni les annotations et les notes de chacun. Une colonne ajoutée à la
bibliothèque, _Document type_, distingue livres, bandes dessinées, mangas, journaux et magazines, et
d'autres décrivent les numéros de ces derniers et leurs articles : gardez-les pour que Rayonne les retrouve. Si un fichier manque, le
dossier contient sa liste dans `missing-files.txt`. Calibre n'accepte pas les langues qu'il ne
connaît pas : elles sont laissées de côté, et la fenêtre dit lesquelles.

Les PDF numérisés sont exportés tels qu'ils ont été ajoutés. Si certains ont une version avec texte, la
fenêtre propose d'**Exporter les PDF avec texte à la place des originaux numérisés**.

## Vos annotations et vos notes

- Pour un livre : **Exporter mes annotations et notes sur ce livre**, sur sa fiche.
- Pour tous : **Exporter mes annotations, notes et critiques**, dans les préférences. Ce que vous avez
  écrit dans une bibliothèque masquée n'y figure pas, sauf si vous l'affichez.
