# Lire avec une application

KOReader, Moon+ Reader et les autres applications qui connaissent les catalogues OPDS
peuvent parcourir vos bibliothèques et y prendre des livres.

1. Ouvrez les **Préférences**. Sous **Jetons d’API**, donnez un nom au jeton, par exemple
   « Liseuse », puis choisissez **Créer**.
2. Copiez le jeton : il n'est affiché qu'une fois.
3. Dans l'application, ajoutez un catalogue OPDS avec :
   - l'adresse affichée sous **Lire avec une application (OPDS)** ;
   - n'importe quel nom d'utilisateur ;
   - le jeton comme mot de passe. Celui de votre compte n'est pas accepté.

L'application ne propose que les livres que vous avez le droit de télécharger.

Créez un jeton par appareil. Si vous en perdez un, choisissez **Révoquer** à côté de
son jeton : les autres continuent de fonctionner.

Un jeton donne le même accès que vous à vos livres. Ne le partagez pas. Il permet aussi à
un programme d'utiliser l'API, décrite à l'adresse `/api/docs` de votre serveur.
