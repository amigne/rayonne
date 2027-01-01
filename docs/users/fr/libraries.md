# Bibliothèques et partage

- [Créer une bibliothèque](#créer-une-bibliothèque)
- [La partager](#la-partager)
- [Combiner plusieurs bibliothèques](#combiner-plusieurs-bibliothèques)
- [Déplacer un livre vers une autre bibliothèque](#déplacer-un-livre-vers-une-autre-bibliothèque)
- [Masquer une bibliothèque](#masquer-une-bibliothèque)
- [La corbeille](#la-corbeille)

## Créer une bibliothèque

Dans la barre de gauche, choisissez **Nouvelle bibliothèque** et donnez-lui un nom. Vous en êtes
l'administrateur, et personne d'autre ne la voit tant que vous ne la partagez pas, pas
même les administrateurs du serveur.

Sur un petit écran, le bouton en haut à gauche ouvre cette barre.

## La partager

1. Ouvrez la bibliothèque, puis **Gérer** et **Partager**.
2. Donnez l'adresse e-mail de la personne. Elle doit déjà avoir un compte.
   Si chacun peut s'inscrire sur votre serveur, demandez-lui d'abord si ce compte est bien le sien :
   les adresses ne sont pas vérifiées.
3. Choisissez son rôle, et si elle peut télécharger les fichiers.
4. Choisissez **Ajouter**.

| Rôle | Permet de |
|---|---|
| **Lecture** | chercher et lire les livres, les annoter et les noter |
| **Lecture/écriture** | en plus : ajouter, modifier et mettre à la corbeille des livres |
| **Administrateur** | en plus : partager, importer, exporter et supprimer définitivement |

**Téléchargement** est un droit à part. Sans lui, une personne lit dans le navigateur,
mais ne peut pas enregistrer les fichiers.

Le même écran permet de changer un rôle ou de retirer un accès. Une bibliothèque garde
toujours au moins un administrateur.

**Journal d’audit**, dans **Gérer**, montre qui a ajouté, modifié ou supprimé quoi. Ce que chacun
lit, annote ou note n'y figure pas.

## Combiner plusieurs bibliothèques

**Toutes les bibliothèques** montre tous vos livres ensemble. Pour n'en réunir que certaines,
choisissez **Combiner des bibliothèques…**. Si vous donnez un nom à cet ensemble, il devient un
catalogue et reste dans la barre de gauche.

![La fenêtre qui combine des bibliothèques, avec un nom de catalogue](images/catalogue.png)

Un catalogue est personnel. Le crayon à côté de son nom permet de le modifier ou de le
supprimer, ce qui ne touche pas aux livres.

## Déplacer un livre vers une autre bibliothèque

Avec une souris, faites glisser le livre depuis la liste, les couvertures ou les étagères,
et déposez-le sur une bibliothèque de la barre de gauche. Celles qui l'acceptent sont
entourées. Au clavier ou sur un écran tactile, choisissez **Déplacer vers…** sur la fiche
du livre.

Il faut pouvoir modifier les livres des deux bibliothèques. Tout suit le livre : sa fiche,
ses fichiers, sa date d'ajout, et les annotations, les notes et les positions de lecture de
chacun. Les informations proposées qui attendaient votre avis sont en revanche écartées.

Pour en déplacer plusieurs, [choisissez-les](browsing.md#choisir-plusieurs-livres) d'abord. Vous
pouvez continuer à utiliser Rayonne pendant le déplacement : un message indique où il en est. Si des
livres ne peuvent pas partir, par exemple parce que l'autre bibliothèque les a déjà, les autres sont
déplacés, et le message nomme ceux qui restent.

Si des personnes n'ont pas accès à la nouvelle bibliothèque, Rayonne dit combien ne verront
plus le livre et vous demande votre accord. Après le déplacement, **Annuler** le remet où il
était.

## Masquer une bibliothèque

Vous partagez votre écran, ou quelqu'un peut voir votre ordinateur ? Une bibliothèque masquée
n'apparaît plus nulle part pour vous : ni dans la barre de gauche, ni dans les recherches, ni dans
les suggestions.

Ouvrez la bibliothèque, puis choisissez **Masquer cette bibliothèque** dans **Gérer**. Cela ne vaut
que pour votre compte, quel que soit votre rôle. Les autres membres ne voient aucune différence.

Pour la revoir :

1. Dans le menu du compte, choisissez **Afficher les bibliothèques masquées**.
2. Donnez votre mot de passe. Toutes vos bibliothèques masquées s'affichent, avec un œil barré.

Elles se masquent de nouveau après 5 minutes. **Durée d’affichage, en minutes**, dans les
**Préférences**, change ce délai. Une bibliothèque ouverte, ou un livre que vous lisez, reste affiché
jusqu'à ce que vous le quittiez.

Pour les masquer tout de suite, appuyez sur la touche F8, ou choisissez **Masquer maintenant** en haut
de la page. Tous les onglets reviennent alors au début. Votre place dans le livre est gardée, mais ce
que vous étiez en train d'écrire ou d'envoyer est perdu. Sur certains ordinateurs portables, la touche
F8 demande aussi la touche Fn.

Pendant qu'une bibliothèque est affichée, **Ne plus masquer cette bibliothèque**, dans **Gérer**, la
rend de nouveau ordinaire.

C'est une discrétion à l'écran, pas un chiffrement :

- les autres membres et l'administrateur du serveur gardent leurs accès ;
- une personne qui connaît votre mot de passe peut l'afficher ;
- les fichiers déjà enregistrés sur votre appareil y restent.

Vos jetons d'API, vos assistants d'IA et vos applications de lecture ne peuvent pas donner de mot de
passe : ils n'ont plus accès à une bibliothèque masquée, même si vous l'aviez choisie pour eux.

## La corbeille

**Mettre à la corbeille**, sur la fiche d'un livre, le retire de la bibliothèque sans rien
effacer. **Corbeille**, dans **Gérer**, permet de le retrouver :

- **Restaurer** le remet à sa place, avec les annotations et les notes de chacun ;
- **Supprimer définitivement** efface le livre, ses fichiers, ses annotations et ses notes. Seul un
  administrateur de la bibliothèque peut le faire, et il n'y a pas de retour possible.
