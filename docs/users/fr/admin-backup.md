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
   (umask 077 && docker compose exec -T db pg_dump -U rayonne -Fc rayonne > rayonne.dump)
   docker compose run --rm --no-deps -T app tar -C /data/objects -c . > objects.tar
   ```

   Avec un stockage S3, sauvegardez plutôt le bucket avec les outils de votre
   fournisseur.

3. Redémarrez :

   ```bash
   docker compose start app worker
   ```

4. Copiez `rayonne.dump` et `objects.tar` sur une autre machine. Gardez `.env`, qui
   contient la clé maîtresse, **séparément**. Après un
   [changement de la clé maîtresse](../../encryption.md#change-the-master-key) (en anglais), les
   sauvegardes plus anciennes ont toujours besoin de l'ancienne : gardez-la avec leur date.

`objects.tar` est chiffré, mais `rayonne.dump` contient les fiches et le texte des
livres : protégez-le.

## Restaurer

1. Placez dans un dossier du serveur `docker-compose.yml`, `.env`, `rayonne.dump` et
   `objects.tar`. Indiquez dans `.env` la version qui a fait la sauvegarde, avec
   `RAYONNE_VERSION`, et la clé maîtresse de ce moment-là, avec `RAYONNE_MASTER_KEY`.

2. Si Rayonne a déjà tourné sur ce serveur, videz-le. **Cela supprime définitivement tous ses
   livres et sa base** : vérifiez d'abord que vous avez les deux fichiers de la sauvegarde.

   ```bash
   docker compose down --volumes
   ```

3. Restaurez la base et les fichiers :

   ```bash
   docker compose up -d --wait db
   docker compose exec -T db pg_restore -U rayonne -d rayonne --clean --if-exists < rayonne.dump
   docker compose run --rm --no-deps -T app tar -C /data/objects -x < objects.tar
   ```

   Avec un stockage S3, ne lancez pas la dernière commande. Redonnez au bucket le contenu qu'il
   avait lors de la sauvegarde, avec les outils de votre fournisseur. Les fichiers ajoutés depuis
   ne gênent pas.

4. Démarrez Rayonne, puis ouvrez un livre pour vérifier :

   ```bash
   docker compose up -d
   ```

Essayez une restauration sur une autre machine avant d'en avoir besoin. Avec un stockage S3, **ne le
faites jamais avec le bucket que Rayonne utilise** : copiez la sauvegarde du bucket dans un autre, et
indiquez son nom avec `RAYONNE_S3_BUCKET` dans le `.env` de cette machine avant de démarrer quoi que
ce soit. Sinon, ce qui est supprimé pendant l'essai le serait pour tout le monde.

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
