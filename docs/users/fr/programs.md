# Utiliser vos bibliothèques depuis un programme

Un script, ou un outil fait par quelqu'un d'autre, peut travailler à votre place dans vos
bibliothèques : ajouter des fichiers avec leur fiche, trouver un livre par son ISBN, corriger de
nombreuses fiches, ou tenir à jour ailleurs une liste de vos livres.

1. Ouvrez les **Préférences**. Sous **Jetons d’API**, donnez au jeton le nom du programme.
2. Choisissez son **Usage** : **Lecture seule** pour chercher des livres, **Gestion des documents**
   pour en ajouter et en modifier. Décochez ensuite ce dont le programme n'a pas besoin.
3. Sous **Où**, choisissez les bibliothèques où il travaille.
4. Choisissez **Créer**, puis donnez au programme le jeton et l'adresse de votre serveur, suivie de
   `/api/v1`.

Le programme agit en votre nom. Il ne fait jamais plus que vous, et ce qu'il change figure dans le
journal d'audit de la bibliothèque avec le nom de son jeton.

Pour l'arrêter, choisissez **Révoquer** à côté de son jeton.

## À quoi s'attendre

- Un programme qui supprime des livres les met à la corbeille, où vous pouvez les restaurer. Seul un
  jeton avec **Supprimer définitivement** peut aller plus loin, et seulement dans les bibliothèques
  que vous administrez. Ce droit lui permet aussi de supprimer un des fichiers d'un livre, qui ne
  passe pas par la corbeille.
- Un programme qui fait trop de requêtes doit attendre un peu. L'administrateur choisit la limite.
- Un programme fait pour la première version de cette API continue de fonctionner quand le serveur est
  mis à jour.

## En écrire un

Le guide pour ceux qui écrivent des programmes se trouve
[dans la documentation du projet](../../api.md), en anglais, avec des exemples. Votre serveur décrit
tout ce qui est possible à l'adresse `/api/docs`.
