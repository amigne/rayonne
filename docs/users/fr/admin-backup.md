# Sauvegarder, restaurer, mettre à jour

- [Sauvegarder](#sauvegarder)
- [Restaurer](#restaurer)
- [Mettre à jour](#mettre-à-jour)

Lancez toutes les commandes dans le dossier qui contient `docker-compose.yml`.

## Sauvegarder

Trois choses sont nécessaires : la base de données, les fichiers et la clé maîtresse.

1. Arrêtez Rayonne, pour que la base et les fichiers correspondent :

   ```bash
   docker compose stop app worker
   ```

2. Copiez la base et les fichiers :

   ```bash
   docker compose exec -T db pg_dump -U rayonne -Fc rayonne > rayonne.dump
   docker compose run --rm --no-deps -T app tar -C /data/objects -c . > objects.tar
   ```

   Avec un stockage S3, sauvegardez plutôt le bucket avec les outils de votre
   fournisseur.

3. Redémarrez :

   ```bash
   docker compose start app worker
   ```

4. Copiez `rayonne.dump` et `objects.tar` sur une autre machine. Gardez `.env`, qui
   contient la clé maîtresse, **séparément**.

`objects.tar` est chiffré, mais `rayonne.dump` contient les fiches et le texte des
livres : protégez-le.

## Restaurer

Sur un nouveau serveur, ou après avoir vidé l'ancien :

1. Placez dans un dossier `docker-compose.yml`, `.env`, `rayonne.dump` et `objects.tar`.
   Indiquez dans `.env`, avec `RAYONNE_VERSION`, la version qui a fait la sauvegarde.

2. Restaurez la base et les fichiers :

   ```bash
   docker compose up -d --wait db
   docker compose exec -T db pg_restore -U rayonne -d rayonne --clean --if-exists < rayonne.dump
   docker compose run --rm --no-deps -T app tar -C /data/objects -x < objects.tar
   ```

3. Démarrez Rayonne, puis ouvrez un livre pour vérifier :

   ```bash
   docker compose up -d
   ```

Essayez une restauration avant d'en avoir besoin.

## Mettre à jour

1. Lisez les [notes de la version](https://github.com/amigne/rayonne/releases), puis
   faites une sauvegarde.
2. Changez `RAYONNE_VERSION` dans `.env`.
3. Téléchargez la nouvelle image et redémarrez :

   ```bash
   docker compose pull
   docker compose up -d
   ```

La base est mise à jour au démarrage. Pour revenir à la version précédente, il faut
restaurer la sauvegarde.
