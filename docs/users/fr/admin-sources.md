# Métadonnées, IA et recherche par le sens

- [Sources publiques](#sources-publiques)
- [IA](#ia)
- [Recherche par le sens](#recherche-par-le-sens)
- [Liens vers les librairies](#liens-vers-les-librairies)
- [Suggestions de livres absents](#suggestions-de-livres-absents)

Ces réglages sont dans le menu du compte, sous **Administration**, dans des onglets. Tous sont facultatifs. Les clés
sont chiffrées et ne sont plus jamais affichées.

## Sources publiques

Sous **Sources de métadonnées** :

- **Open Library** est activée au départ, sans compte ni clé ;
- **Bibliothèque nationale de France**, **Deutsche Nationalbibliothek** et
  **Biblioteca Nacional de España** aussi : elles connaissent le mieux les livres en
  français, en allemand et en espagnol ;
- **Grand Comics Database** aussi, pour les bandes dessinées seulement, avec le rôle de chacun ;
- **Zeitschriftendatenbank** et **Wikidata** aussi, pour les journaux et les magazines seulement ;
- **Google Books** demande une clé d'API, à créer dans la console Google Cloud.

Elles reçoivent l'ISBN d'un livre, ou son titre, son auteur et sa langue, et pour une bande dessinée
sa série et son numéro. Pour un journal ou un magazine nouveau dans une bibliothèque, elles reçoivent son
ISSN, ou son nom et sa langue.

La Grand Comics Database limite les demandes : environ 120 nouvelles bandes dessinées sont complétées
par jour. Avec le jeton d'un compte chez elle, environ 450 le sont. Les autres attendent leur tour,
sans rien avoir à faire. [Comment obtenir un jeton](../../metadata.md#public-sources) : ne donnez
jamais le mot de passe. Ses données sont sous une licence, CC BY-SA 4.0, qui demande de la nommer
quand vous les partagez.

### Modules de sources

Un module est un petit programme, à côté de Rayonne, qui cherche des livres dans un autre catalogue.
[Comment en écrire ou en installer un](../../source-modules.md) (en anglais).

1. Choisissez **Ajouter un module** et donnez son adresse, avec sa clé s'il en demande une.
2. **Essayer** montre son nom et ce qu'il fournit, ou pourquoi il ne répond pas.
3. Choisissez si vous voulez **Compléter aussi les nouveaux documents avec lui**. Un module dont les réponses ne
   peuvent pas être conservées est seulement interrogé à la main.
4. Choisissez **Enregistrer**. Ses valeurs portent son nom dans les fiches.

Celui qui fait fonctionner un module répond de son droit d'utiliser ce catalogue. **Interroger ce module**
le désactive sans le supprimer.

### Interrogation automatique

Sauf Google Books, les sources publiques sont aussi interrogées toutes seules pour chaque nouveau document, à moins que
les administrateurs de sa bibliothèque ne désactivent **Complétion automatique**, dans **Gérer**. Sans
aucune source, rien n'est demandé.

## IA

Une IA peut résumer un livre, proposer des étiquettes et compléter une fiche. Elle reçoit
la fiche et les étiquettes les plus utilisées de la bibliothèque, jamais le texte du livre. Pour un numéro de journal ou de magazine, elle reçoit aussi
le nom de ses fichiers et leurs métadonnées.

1. Sous **IA**, choisissez le fournisseur : Anthropic, ou tout service compatible
   avec OpenAI, y compris un serveur chez vous.
2. Donnez la clé, et le modèle si celui proposé ne convient pas.
3. Pour un modèle dont Rayonne ne connaît pas le prix, indiquez-le : il sert à estimer le
   coût avant chaque demande groupée. Videz les deux champs pour le retirer.

Des limites mensuelles, en jetons, plafonnent l'usage de l'IA par utilisateur et pour tout
le serveur. Une fois une limite atteinte, les demandes s'arrêtent jusqu'au mois suivant.

Ce service est payant chez la plupart des fournisseurs. Fixez aussi une limite de dépense
dans votre compte chez eux.

## Recherche par le sens

L'installation avec Docker Compose la comprend. Le modèle, de 374 Mo, est téléchargé au
premier démarrage, et le texte des livres ne quitte pas votre serveur.

Un processeur courant suffit pour quelques centaines de livres. Comptez quelques minutes
par livre. **Indexation**, dans le menu **Gérer** d'une bibliothèque, montre l'avancement.

Sans ce serveur local, une clé sous **Recherche par le sens** confie le calcul à Voyage. Les
fiches et le texte des recherches lui sont envoyés, et la recherche porte alors sur les seules
fiches.

## Liens vers les librairies

Sous **Librairies**, choisissez les sites que **Trouver sur…** propose sur la fiche d'un livre.
Kobo et les sites d'Amazon en français, en allemand et en anglais y sont au départ.

1. Sous **Site d’Amazon à ajouter**, choisissez un autre pays, puis **Ajouter**. Pour tout autre
   site, choisissez **Ajouter un autre site** et donnez l'adresse de sa recherche.
2. **En premier pour les livres en** donne les langues d'un site : il passe alors en premier pour
   ces livres. Les autres gardent l'ordre de la liste.
3. Désactivez ou retirez les sites inutiles, puis **Enregistrer**. Sans aucun site, les livres
   n'ont pas ces liens.

Un site n'est contacté que si quelqu'un suit un lien. Rayonne n'y lit rien.

## Suggestions de livres absents

Sous **Livres absents**, choisissez la part maximale de livres absents parmi les
suggestions. Leurs liens mènent aux sites choisis sous **Librairies**. Avec 0, ces suggestions sont désactivées.

[Plus de détails sur les sources et l'IA](../../metadata.md) et
[sur la recherche](../../search.md) (en anglais).
