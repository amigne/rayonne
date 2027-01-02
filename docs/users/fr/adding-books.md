# Ajouter et compléter des livres

- [Ajouter des fichiers](#ajouter-des-fichiers)
- [Importer une bibliothèque Calibre](#importer-une-bibliothèque-calibre)
- [Modifier une fiche](#modifier-une-fiche)
- [Choisir le type](#choisir-le-type)
- [Les auteurs d'une bande dessinée](#les-auteurs-dune-bande-dessinée)
- [Décrire un journal ou un magazine](#décrire-un-journal-ou-un-magazine)
- [Lister les articles d'un numéro](#lister-les-articles-dun-numéro)
- [Les nouveaux livres complétés tout seuls](#les-nouveaux-livres-complétés-tout-seuls)
- [Les documents numérisés](#les-documents-numérisés)
- [Compléter une fiche](#compléter-une-fiche)
- [Compléter plusieurs livres](#compléter-plusieurs-livres)
- [Harmoniser les noms](#harmoniser-les-noms)

## Ajouter des fichiers

1. Ouvrez une bibliothèque où vous pouvez écrire, puis choisissez **Ajouter**.
2. Glissez vos fichiers EPUB, PDF, CBZ, CBR, AZW3, AZW, MOBI ou PRC, ou choisissez **Choisir des fichiers**.

Plus rapide encore : déposez les fichiers sur une bibliothèque de la barre de gauche, ou
n'importe où parmi les livres affichés. Pendant que vous les glissez, Rayonne indique où ils
iraient. Si plusieurs bibliothèques sont affichées, il demande **Dans quelle bibliothèque ?**
et ne propose que celles où vous pouvez écrire. L'avancement et les résultats s'affichent en
bas à droite.

La ligne d'un fichier se remplit pendant son envoi, avec le pourcentage. Elle indique ensuite
*Traitement…* pendant que le serveur vérifie et range le fichier, ce qui peut durer un peu s'il est gros.

Rayonne lit dans chaque fichier le titre, les auteurs, la couverture et le reste. Pour
chaque fichier, vous voyez :

- **Importé** : le livre est dans la bibliothèque ;
- **Doublon** : le même fichier y était déjà ;
- **Restauré depuis la corbeille** : il était dans la corbeille, et retrouve sa place ;
- **Échec** : la raison est indiquée.

Rayonne écrit ce qu'il lit d'une seule façon : « HUGO, Victor (1802-1885) » devient « Victor
Hugo », et « LE PETIT PRINCE (French Edition) » devient « Le Petit Prince ». Dans le doute, il
laisse le texte tel quel. Ce que vous écrivez vous-même n'est jamais modifié.

### Des fichiers plus légers

Peu après l'ajout, Rayonne allège les fichiers EPUB et CBZ : il en retire ce qui ne sert à rien,
comme les fichiers que le livre ne montre jamais ou les copies d'une même image, et compresse mieux
les images, sans aucune perte. Le livre reste le même, avec vos positions de lecture, surlignages et
notes. Les livres ajoutés avant une mise à jour de Rayonne sont allégés eux aussi, peu à peu.

Sous **Formats**, la fiche du livre indique la taille actuelle du fichier. Un fichier protégé,
signé ou abîmé reste tel quel, comme les PDF, les CBR et les livres Kindle. L'original d'un fichier allégé n'est pas
conservé.

Certains fichiers EPUB cachent d'autres livres entiers. Rayonne les en sort : chacun devient un document
de la bibliothèque, avec l'étiquette `SYSTEM:Embedded`, sauf si elle l'a déjà. Pour les fichiers qui
étaient déjà là, lancez vous-même le nettoyage, comme ci-dessous.

Les administrateurs d'une bibliothèque peuvent recommencer, par exemple après une mise à jour, et
voir ce qui a été décidé :

1. Choisissez **Nettoyer les fichiers**, dans **Gérer** pour toute la bibliothèque, après **Choisir
   des documents** pour quelques-uns, ou sur la fiche d'un livre pour lui seul.
2. Pour savoir d'abord ce qui changerait, choisissez **Simuler** : rien n'est touché, et le journal dit
   ce que ferait le nettoyage.
3. Lancez le nettoyage. Vous pouvez fermer la fenêtre : il continue. **Arrêter le nettoyage** laisse
   tels quels les fichiers qui n'ont pas encore été examinés.
4. Le **Journal du nettoyage** dit, pour chaque fichier, ce qui a été retiré, réuni ou allégé, et
   pourquoi le reste ne l'a pas été. **Gardé ou refusé** ne montre que ce dernier cas, et
   **Livres trouvés dans d’autres** les livres cachés, avec un lien vers leur fiche.
   **Télécharger le journal** l'enregistre comme texte.

### Donner un autre fichier à un livre

Un livre peut avoir un fichier par format. Pour en ajouter un, ou remplacer celui qu'il a,
ouvrez la fiche du livre et déposez-y le fichier, ou choisissez **Ajouter ou remplacer un
fichier** sous **Formats**.

Rayonne demande confirmation avant de remplacer un fichier : l'actuel est perdu. La fiche ne
change pas. Les positions de lecture, surlignages et notes sont conservés, mais peuvent ne
plus correspondre au texte.

## Importer une bibliothèque Calibre

Il faut être administrateur de la bibliothèque.

1. Choisissez **Importer**.
2. Choisissez où se trouve votre bibliothèque :
   - **Nextcloud** : donnez son adresse, comme dans votre navigateur, et le dossier qui
     contient `metadata.db`. **Se connecter à Nextcloud** ouvre sa page dans un autre
     onglet : connectez-vous et autorisez l'accès, dans les 20 minutes. Revenez ensuite à
     Rayonne, qui continue de lui-même et ne voit jamais votre mot de passe.
   - **WebDAV**, pour les autres serveurs de fichiers : donnez l'adresse, votre nom
     d'utilisateur, votre mot de passe et le dossier qui contient `metadata.db`. Rayonne
     garde ce mot de passe, chiffré, jusqu'à la fin de l'import, puis l'efface. Utilisez de
     préférence un mot de passe d'application, si votre serveur en propose.
3. L'analyse indique ce que l'import ferait, sans rien écrire. Elle cite les langues qui
   n'existent pas, que l'import laisse de côté.
4. **Confirmer l’import** le lance. Les livres déjà présents sont laissés de côté : un import
   peut être recommencé.

Calibre complète l'année d'un livre avec le 1er janvier. Une telle date devient l'année seule : si le livre
est vraiment sorti ce jour-là, indiquez-le à nouveau dans **Modifier les métadonnées**.

L'import se fait sur le serveur : vous pouvez fermer la page, ou éteindre votre ordinateur. La
bibliothèque montre où il en est, et les livres y apparaissent un par un. Ailleurs, un petit
bouton en haut de la page rappelle l'import en cours et y ramène.

- Si la source ne répond plus, l'import attend et recommence de lui-même, aussi longtemps qu'il
  le faut. **Réessayer maintenant** évite d'attendre.
- Si la source refuse l'accès, par exemple parce que votre mot de passe a changé, choisissez
  **Donner un nouvel accès** : l'import continue où il en était.
- **Arrêter l’import** garde les livres déjà importés. Un nouvel import ajoute les autres.
- À la fin, les fichiers qui n'ont pas pu être importés sont cités, avec la raison. **Réessayer
  ces fichiers** les demande de nouveau.

Vous ne pouvez avoir qu'un import en cours à la fois, et une bibliothèque aussi.

Après un import depuis Nextcloud, ou si vous renoncez, Rayonne fait supprimer son accès. Si
Nextcloud ne le confirme pas, un message vous demande de supprimer vous-même _Rayonne_
dans les paramètres personnels de Nextcloud, sous _Sécurité_, _Appareils et sessions_.

Si l'administrateur du serveur l'a permis, **Chemin serveur** lit un dossier du
serveur lui-même.

## Modifier une fiche

**Modifier les métadonnées**, sur la fiche d'un livre, change tout ce qu'elle contient, y compris la
couverture. Pendant la saisie, les auteurs, séries et étiquettes déjà utilisés dans la
bibliothèque sont proposés.

Sous **Couverture**, choisissez parmi les images du document : celle que le fichier désigne, sa première
page ou sa première image. Pour en avoir d'autres :

- **Chercher dans les bases** demande celles des sources que l'administrateur a activées ;
- **Choisir une image de cet appareil** prend un fichier de votre ordinateur ou de votre téléphone ;
- **Adresse d’une image** va la chercher sur un site web public. Vous pouvez aussi déposer une image
  dans ce cadre.

Rien ne change avant **Enregistrer**. Une couverture que vous avez choisie n'est jamais remplacée
toute seule, et **Couverture précédente**, sur la fiche, reprend celle d'avant.

La **Date de publication** d'un livre ou d'une bande dessinée dit ce que vous savez : un **Jour**, un
**Mois et année** ou une **Année** seule. Elle est toujours affichée telle que vous l'avez donnée.
Choisissez **Inconnue** si personne ne la connaît : Rayonne n'en affiche alors aucune, et n'en cherche
plus.

Les **Langues** se choisissent par leur nom, ou par un code comme `fr`. Un document peut en avoir
plusieurs : la première est celle de la recherche dans son texte. Seules les langues qui existent
peuvent être ajoutées. Une ancienne langue marquée _inconnue_ reste jusqu'à ce que vous changiez les
langues du document : retirez-la alors, ou remplacez-la.

## Choisir le type

Chaque document est un **Livre**, une **Bande dessinée**, un **Manga**, un **Journal** ou un
**Magazine**. Un manga s'ouvre de droite à gauche, et c'est une bande dessinée pour tout le reste. Un fichier
CBZ ou CBR est ajouté comme bande dessinée, ou comme manga s'il le dit, et tout autre fichier comme livre.
Pour faire des mangas de toute une série, filtrez-la et changez le type de tous ses tomes à la fois. Quelques minutes plus tard, Rayonne reconnaît les journaux et les magazines
parmi les PDF et les EPUB, si la bibliothèque
[complète ses nouveaux documents](#les-nouveaux-livres-complétés-tout-seuls).

- Pour un document, choisissez son **Type** dans **Modifier les métadonnées**.
- Pour plusieurs, filtrez-les ou [choisissez-les](browsing.md#choisir-plusieurs-livres), puis choisissez
  **Changer le type** dans **Gérer** ou dans **Actions**.

Votre choix reste quand vous ajoutez ou remplacez un fichier, et rien d'autre ne se perd dans la
fiche : vous pouvez revenir en arrière.

## Les auteurs d'une bande dessinée

Pour une bande dessinée, **Modifier les métadonnées** a un champ par rôle : **Scénario**,
**Dessin**, **Encrage**, **Couleurs**, **Lettrage**, **Couverture** et **Traduction**. Chacun
accepte plusieurs personnes, affichées dans l'ordre où vous les ajoutez, et une même personne peut
être dans plusieurs champs.

Rayonne les remplit quand le fichier CBZ ou CBR dit qui a fait quoi. Les personnes des bandes
dessinées déjà présentes sont sous **Auteurs sans rôle précisé** : pour leur en donner un,
retirez-les de ce champ et ajoutez-les au bon.

Les listes ne nomment que ceux qui ont écrit ou dessiné la bande dessinée, et ceux dont le rôle
n'est pas précisé. La recherche et le filtre par auteur trouvent tout le monde.

## Décrire un journal ou un magazine

Un numéro n'a ni auteur ni tome. **Modifier les métadonnées** demande à la place :

- le **Titre du journal** ou le **Titre du magazine**, seul obligatoire. Ceux de la bibliothèque
  sont proposés ;
- la **Périodicité**, à indiquer une fois : elle vaut pour tous les numéros du même titre ;
- l'**ISSN de la publication (facultatif)**, imprimé près du code-barres ou de l'éditeur ;
- le **Numéro**, qui peut contenir du texte, comme `12-13` ou `Hors-série 5` ;
- la **Date de publication**, sous la forme qui convient à la périodicité : par exemple une semaine
  et une année pour un hebdomadaire, un mois et une année pour un mensuel. Elle est toujours
  affichée telle que vous l'avez donnée ;
- l'**Édition**, comme `Lausanne` ou `Soir`, pour distinguer celles d'un même jour ;
- le **Titre du numéro (facultatif)**, utile pour un numéro spécial. Sans lui, Rayonne affiche le
  nom, la date, le numéro et l'édition.

Quand un livre devient un journal ou un magazine, sa série, ou sinon son titre, est proposée comme
nom, et son tome comme numéro. Vérifiez-les avant d'enregistrer. Ses auteurs ne sont plus affichés,
mais reviennent si vous le remettez en livre.

Si vous changez la périodicité, les dates déjà données restent.

## Lister les articles d'un numéro

Sur la fiche d'un journal ou d'un magazine, choisissez **Ajouter des articles**, ou **Modifier les
articles** s'il y en a déjà. Donnez pour chacun :

- son **Titre**, seul obligatoire ;
- ses **Auteurs**, qui ne deviennent pas ceux du numéro ;
- sa **Rubrique**, comme `Sport` ;
- sa **Première page dans le fichier**, qui peut différer du numéro imprimé sur la page. Choisir
  l'article ouvre alors la lecture à cet endroit.

**Monter** et **Descendre** changent leur ordre. Tous ceux qui voient le numéro voient ses articles,
et les trouvent par titre ou par auteur avec la recherche.

## Les nouveaux livres complétés tout seuls

Après l'ajout d'un livre ou d'une bande dessinée, Rayonne cherche dans des sources publiques ce que
le fichier ne dit pas, et remplit la fiche. Cela prend quelques minutes, ou plus après un gros import.
Ce que vous écrivez n'est jamais remplacé, et un import de Calibre ne reçoit que ce qui lui manque.

Quand Rayonne n'est pas sûr, par exemple si deux sources donnent des éditeurs différents, le livre
est marqué **À vérifier** :

1. Choisissez **À vérifier**, au-dessus des livres, pour ne voir que ceux-là. Leur nombre est à côté.
2. Ouvrez-en un. Sa page dit pourquoi, et montre les valeurs trouvées, avec leur source.
3. Gardez la valeur actuelle, choisissez-en une autre, ou écrivez la vôtre sous **Autre valeur**.
4. **Confirmer**, ou **Confirmer et passer au suivant**. Le livre n'est plus marqué.

Pour confirmer beaucoup de livres tels quels, choisissez **Confirmer plusieurs documents** dans
**Gérer**.

**Origine des informations**, sur la page d'un livre, donne la provenance de chaque valeur et sa
date. **Annuler la complétion** remet les valeurs d'avant, sauf ce que quelqu'un a modifié ou confirmé
depuis.

Une couverture absente, vide ou trop petite est aussi recherchée. Si aucune n'est trouvée, Rayonne en
compose une avec le titre et les auteurs. Sur la page du livre, **Couverture précédente** reprend
celle d'avant.

Si l'administrateur du serveur a configuré une IA, elle départage les sources qui ne sont pas
d'accord. Elle ne peut pas écrire de valeur elle-même, sauf un résumé et des étiquettes quand aucune
source n'en a. L'origine des informations dit ce qu'elle a choisi, et entre quelles valeurs.

Aucune source ne connaît certains livres. **Laisser l’IA décrire les livres qu’aucune source ne
connaît** lui permet d'écrire leur résumé et leurs étiquettes, si elle dit connaître le livre. Rien ne
permet de vérifier ce qu'elle écrit : ces livres sont à vérifier, et leur fiche dit qu'une IA a écrit la
description. Cette option est désactivée au départ.

Les administrateurs d'une bibliothèque trouvent **Complétion automatique** dans **Gérer**. Ils
peuvent la désactiver, se passer de l'IA, compléter les livres déjà présents, suivre l'avancement, l'arrêter, et annuler
ce qui a été fait à tous les livres d'un import.

### Les journaux et les magazines

Rayonne reconnaît aussi les numéros de journaux et de magazines, les range avec ceux du même nom, et
lit leur numéro, leur date et leur édition dans le nom du fichier et sur sa première page. Un nom clair
aide, comme `Le Monde 2026-12-26` ou `Science n° 4123`.

Un numéro est marqué **À vérifier** quand son nom est nouveau dans la bibliothèque, quand sa date n'a
pas été trouvée, quand son numéro et sa date ne suivent pas ceux des autres, ou quand la bibliothèque
l'a déjà. Si un livre ressemble seulement à un numéro, il reste un livre : choisissez son **Type** pour
dire ce qu'il est.

Le nom d'une nouvelle publication, ou son ISSN, est envoyé à des catalogues de périodiques. Les numéros
suivants ne demandent plus rien.

## Les documents numérisés

Certains PDF et EPUB ne sont que des images de pages. Rayonne en reconnaît le texte tout seul, sans
l'envoyer nulle part, pour que la recherche le trouve. Cela prend quelques secondes par page. Le
fichier reste tel quel, et les bandes dessinées sont laissées de côté.

La page du livre montre l'avancement. Elle dit aussi que le texte a été reconnu, car il peut contenir
des erreurs : la recherche peut manquer un mot. La langue vient de la fiche : si le résultat est
mauvais, indiquez la bonne, puis choisissez **Relire ces pages**.

Les pages courbées, anciennes ou mal imprimées sont relues une seconde fois d'elles-mêmes, plus tard
et plus lentement. Rayonne garde le meilleur des deux textes de chaque page. Les administrateurs de la
bibliothèque peuvent le demander pour n'importe quel livre avec **Tenter une meilleure lecture**. La
page du livre indique aussi combien de pages n'ont pas pu être bien lues.

Pour sélectionner ou copier ce texte dans un autre programme, choisissez **PDF avec texte** sur la page
du livre, si vous avez le droit de le télécharger. C'est un autre fichier, fait en un instant, avec les
mêmes pages : l'original reste. Les documents signés ou protégés n'en ont pas.

Les administrateurs d'une bibliothèque trouvent **Documents numérisés** dans **Gérer**. Ils peuvent
désactiver cette lecture, lire les documents déjà présents, arrêter, et voir les problèmes. Pour
choisir certains documents, utilisez d'abord **Choisir des documents**.

## Compléter une fiche

**Compléter la fiche** cherche ce qui manque auprès de sources publiques et, si
l'administrateur l'a configurée, d'une IA.

1. Choisissez les sources, puis **Chercher**.
2. Comparez les propositions avec la fiche. Vous pouvez corriger une valeur avant de la
   prendre.
3. **Enregistrer la sélection** n'écrit que ce que vous avez choisi.

Une valeur marquée « IA seule, à vérifier » ne vient d'aucune source publique : une IA
peut se tromper, surtout sur les dates, les éditeurs et les ISBN. Le texte de vos livres
n'est jamais envoyé.

Les sources publiques ne connaissent que les livres et les bandes dessinées : ici, seule l'IA est
proposée pour les journaux et les magazines.

## Compléter plusieurs livres

**Compléter**, dans **Gérer**, fait la même recherche pour tous les livres affichés, ou pour
ceux que vous avez désignés avec **Choisir des documents**.

1. Vérifiez le nombre de livres et le coût estimé de l'IA, puis choisissez
   **Lancer**. Vous pouvez fermer la page : le travail continue.
2. Plus tard, **Relire les propositions** vous présente les livres un par un.

Rien n'est enregistré avant votre relecture.

## Harmoniser les noms

**Harmoniser**, dans **Gérer**, trouve les auteurs, séries, éditeurs et étiquettes écrits de
plusieurs façons, comme « Jules Verne » et « Verne, Jules ». Choisissez le nom à garder,
puis **Fusionner**. Une fusion ne peut pas être annulée.
