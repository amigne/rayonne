# Métadonnées, IA et recherche par le sens

- [Sources publiques](#sources-publiques)
- [IA](#ia)
- [Recherche par le sens](#recherche-par-le-sens)
- [Suggestions de livres absents](#suggestions-de-livres-absents)

Ces réglages sont dans le menu du compte, sous **Administration**, dans des onglets. Tous sont facultatifs. Les clés
sont chiffrées et ne sont plus jamais affichées.

## Sources publiques

Sous **Sources de métadonnées** :

- **Open Library** est activée au départ, sans compte ni clé ;
- **Bibliothèque nationale de France**, **Deutsche Nationalbibliothek** et
  **Biblioteca Nacional de España** aussi : elles connaissent le mieux les livres en
  français, en allemand et en espagnol ;
- **Google Books** demande une clé d'API, à créer dans la console Google Cloud.

Elles reçoivent l'ISBN d'un livre, ou son titre, son auteur et sa langue.

Sauf Google Books, elles sont aussi interrogées toutes seules pour chaque nouveau livre, à moins que
les administrateurs de sa bibliothèque ne désactivent **Complétion automatique**, dans **Gérer**. Sans
aucune source, rien n'est demandé.

## IA

Une IA peut résumer un livre, proposer des étiquettes et compléter une fiche. Elle reçoit
la fiche, jamais le texte du livre.

1. Sous **IA**, choisissez le fournisseur : Anthropic, ou tout service compatible
   avec OpenAI, y compris un serveur chez vous.
2. Donnez la clé, et le modèle si celui proposé ne convient pas.
3. Pour un modèle dont Rayonne ne connaît pas le prix, indiquez-le : il sert à estimer le
   coût avant chaque demande groupée.

Des limites mensuelles, en jetons, plafonnent l'usage de l'IA par utilisateur et pour tout
le serveur. Une fois une limite atteinte, les demandes s'arrêtent jusqu'au mois suivant.

Ce service est payant chez la plupart des fournisseurs. Fixez aussi une limite de dépense
dans votre compte chez eux.

## Recherche par le sens

L'installation avec Docker Compose la comprend. Le modèle, de 374 Mo, est téléchargé au
premier démarrage, et le texte des livres ne quitte pas votre serveur.

Un processeur courant suffit pour quelques centaines de livres. Comptez quelques minutes
par livre. **Indexation**, dans le menu **Gérer** d'une bibliothèque, montre l'avancement.

Sans ce serveur local, une clé sous **Recherche par le sens** confie le calcul à Voyage. Seules
les fiches lui sont envoyées, et la recherche porte alors sur elles seules.

## Suggestions de livres absents

Sous **Livres absents**, choisissez la part maximale de livres absents parmi les
suggestions, et les sites où les chercher. Avec 0, ces suggestions sont désactivées.

[Plus de détails sur les sources et l'IA](../../metadata.md) et
[sur la recherche](../../search.md) (en anglais).
