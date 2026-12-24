---
title: Concepts
description: Les notions derrière chaque commande et chaque écran de Barking, de l'identité et la carte de contact aux relais et aux appareils.
---

Barking s'appuie partout sur une poignée de notions : dans le client en ligne de commande, dans l'app iPhone et sur les relais. Cette page les définit une fois pour toutes.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](limits.md).

<!-- figure: concepts-map -->

En résumé : vous détenez une **identité**, que vous partagez sous forme de **carte de contact**. Un premier message arrive chez un nouveau contact comme une **invitation**. Ensuite, chaque message est scellé dans un **paquet** adressé à une **boîte aux lettres** que votre correspondant et vous êtes seuls à savoir calculer. Les paquets attendent sur des **nœuds relais** qu'une **synchronisation** vienne les chercher, et des **accusés de réception** préviennent l'expéditeur qu'ils sont arrivés.

## Identité

Votre identité est une clé racine Ed25519. Elle est tirée d'une **phrase de récupération** de 24 mots anglais (BIP39), affichée une seule fois à la création. Qui détient la phrase détient l'identité : gardez-la hors ligne.

L'**empreinte** est un condensé court et lisible de la clé racine publique : du base32 en minuscules, par groupes de quatre caractères séparés par des tirets. Elle vous identifie auprès de vos contacts. `barking whoami` l'affiche.

Chaque appareil a ses propres clés (une clé de signature Ed25519 et une clé d'accord X25519), et la clé racine signe un certificat pour chacun. Les messages sont chiffrés d'appareil à appareil.

> [!IMPORTANT]
> Avec le client en ligne de commande, restaurer une identité à partir de sa phrase ne restaure ni ses contacts ni l'historique des messages : vous ajoutez vos contacts à nouveau. L'app iPhone peut en plus garder une copie chiffrée de votre liste de contacts sur les relais ; voir [Récupérer sur un nouvel iPhone](../app/recover.md).

## Carte de contact

La carte de contact est ce que vous donnez à quelqu'un pour qu'il puisse vous écrire. Signée par votre clé racine, elle contient vos clés publiques, la liste de vos appareils, les clés nécessaires pour ouvrir une première session avec chacun, et jusqu'à trois indications de relais. Sous forme de texte, elle commence par `barking3:`. `barking card` affiche la vôtre.

Les clés d'une première session changent chaque semaine : une carte vaut donc environ un mois. Au-delà de 37 jours, elle ne sert plus à vous écrire, et l'app indique que la carte est trop ancienne. Les contacts que vous avez déjà apprennent vos nouvelles clés d'eux-mêmes.

Une carte ne contient aucune clé privée. La partager permet de vous écrire, pas de lire vos messages.

Une carte porte aussi un secret d'introduction, le même pour tous vos appareils. Sans lui, personne ne trouve où vous laisser un premier message. Renouveler votre carte en tire un nouveau : toutes les cartes données avant cessent de fonctionner, y compris un code imprimé ou un lien publié, et une demande envoyée avec une ancienne carte est perdue. Les contacts que vous avez déjà, et que vous n'avez pas bloqués, reçoivent la nouvelle carte d'eux-mêmes.

Une carte porte aussi un **timbre d'identité** : la preuve qu'environ une minute de calcul (Argon2id avec 8 Mio de mémoire) a été consacrée à cette identité. Votre appareil le calcule une fois, en tâche de fond, juste après la création ou la récupération de l'identité ; tant qu'il n'est pas prêt, l'app affiche « Préparation de ton identité… » et les invitations attendent. Une carte ou une demande de contact sans timbre valide est refusée. Le timbre donne un coût à la fabrication d'identités en masse ; il ne rend pas une identité rare.

## Invitation et demandes de contact

Ajouter quelqu'un à partir de sa carte lui envoie une **invitation** : les premiers paquets d'une session, trois par appareil (un qui annonce la carte, la carte, et un remplissage). De son côté, elle apparaît comme une **demande de contact** jusqu'à ce qu'il décide.

- **Accepter** vous ajoute comme contact, affiche les messages retenus avec la demande et vous répond.
- **Refuser** clôt la demande. Rien ne vous est renvoyé.
- **Bloquer** clôt la demande et refuse ce qui vient de cet expéditeur jusqu'au déblocage. Vos autres appareils appliquent le blocage eux aussi.

Une invitation peut être renvoyée, au plus une fois par jour.

## Code de sécurité

Le code de sécurité se calcule à partir des deux empreintes : 12 groupes de 5 chiffres, identiques des deux côtés. Comparez-le avec votre contact, en personne ou par un canal de confiance. Si les codes concordent, personne ne s'est glissé entre vous. Vous pouvez alors marquer le contact comme vérifié (`barking safety <contact> --verified` en ligne de commande).

## Boîte aux lettres

Une boîte aux lettres est un identifiant de 16 octets sous lequel les paquets attendent sur les relais. Elle n'est liée à aucun nom ni à aucun compte.

- La boîte aux lettres d'une conversation change chaque jour. Seuls les deux correspondants savent la calculer, à partir d'un secret de leur session.
- Un premier message va dans une **boîte d'introduction**, dérivée des clés publiques du destinataire et du jour. Quiconque détient la carte du destinataire peut la calculer : un relais qui a aussi cette carte peut donc savoir qu'un premier message attend cette personne.

## Paquet

Le paquet est l'unité qui voyage : un message chiffré ou un accusé de réception, enregistré sur disque sous forme de fichier `.pkt`. Il porte un en-tête en clair de 40 octets et existe en trois tailles fixes : 245 octets, 1 Kio ou 16 Kio. Le contenu est complété jusqu'à la taille, si bien qu'un relais apprend laquelle des trois tailles a servi, pas la longueur du texte.

L'en-tête en clair contient ce dont un relais a besoin pour stocker et acheminer le paquet : sa nature (message ou accusé de réception), un nombre de sauts, sa taille, un identifiant de paquet, la date d'expiration et la boîte aux lettres. Un paquet expire 7 jours après avoir été scellé. Le contenu chiffré ne porte pas l'identité de l'expéditeur : le destinataire l'apprend de la session qui le déchiffre.

## Nœud relais

Un nœud relais (`barking-node`) stocke les paquets pour leurs boîtes aux lettres jusqu'à ce que leur destinataire vienne les chercher ou qu'ils expirent. Les clients s'y connectent en QUIC et vérifient son identité d'après l'identifiant de nœud attendu : aucune autorité de certification n'intervient.

Les relais forment une table de hachage distribuée (S/Kademlia). Pour chaque boîte aux lettres, quelques nœuds sont responsables et se recopient les paquets. Un relais ne détient jamais les clés qui ouvriraient un paquet.

## Synchronisation

`barking sync` (ou l'app, à son rythme) fait trois choses d'un coup : il dépose sur les relais responsables les paquets en attente d'envoi, il récupère les paquets qui attendent dans vos boîtes aux lettres, puis il les traite, ce qui comprend l'envoi des accusés de réception. Les récupérations reprennent là où elles s'étaient arrêtées et l'avancement est enregistré : une connexion médiocre ne fait pas tout recommencer.

Les paquets peuvent aussi circuler à la main : `barking send --out <dossier>` écrit des fichiers `.pkt`, et `barking receive` les lit.

## Accusés de réception

Quand un appareil reçoit un message, il renvoie un paquet d'accusé de réception. L'identifiant de paquet d'un message est dérivé d'un secret qui n'existe qu'à l'intérieur du contenu chiffré. Publier ce secret prouve la réception sans révéler qui en accuse réception. Le message s'affiche alors comme distribué.

Un message reste dans la file d'envoi jusqu'au retour de son accusé ou jusqu'à son expiration, environ 7 jours après qu'il a été scellé. `barking outbox` réécrit en fichiers les paquets qui attendent encore un accusé, pour les renvoyer à la main.

## Appareils liés

Une identité peut compter jusqu'à huit appareils. Un nouvel appareil la rejoint par un échange de fichiers avec un appareil qui la détient déjà (offre, demande, acceptation, finalisation), et peut recevoir au passage l'historique chiffré. Les appareils se tiennent ensuite à jour : messages envoyés, contacts ajoutés ou retirés, liste des appareils. Retirer un appareil de la liste signée le révoque.

## Signalements

Vous pouvez signaler un contact ou une demande de contact à NakoCorp, l'éditeur de l'app. L'app prépare un **dossier de signalement** et ouvre un e-mail à NakoCorp avec ce fichier en pièce jointe ; rien ne part avant que vous envoyiez l'e-mail. Le dossier contient la carte du contact, votre empreinte et les messages reçus que vous choisissez (aucun par défaut), en clair, et il est scellé pour que seule la clé de modération de NakoCorp l'ouvre. Les pièces jointes sont décrites, jamais jointes.

Chaque message reçu porte un **cachet** : un engagement signé par l'appareil de l'expéditeur, qui permet à NakoCorp de vérifier que le message signalé est bien celui que ce contact a envoyé. Le prix est le déni : quiconque reçoit un message détient une preuve, transmissible à n'importe qui, que son expéditeur l'a écrit. Voir [Limites](limits.md#ce-que-coûtent-les-mesures-anti-abus).

## Bulletin de modération

NakoCorp publie, sur nakocorp.com, un **bulletin de modération** : une liste signée en Ed25519 des identités qu'elle exclut, un haché par identité. Les relais le servent aux clients, qui vérifient sa signature avec des clés livrées dans l'app et l'appliquent : les messages et les demandes d'une identité exclue sont jetés, et on ne peut plus lui écrire. Un contact exclu affiche un bandeau qui le dit, et depuis quand. Une identité exclue lit toujours ce qu'elle reçoit, mais ne peut plus envoyer, et peut contester l'exclusion par e-mail avec un recours signé. Un bulletin périmé continue de s'appliquer ; l'onglet Réseau affiche son âge.

## Journal de transparence

Chaque appareil tient un journal local de ce qu'il a fait et de ce que les intermédiaires ont pu en voir : quels paquets sont partis, où ils ont été déposés, et ce qu'un relais a pu lire dans leur en-tête. `barking log` l'affiche ; dans l'app, c'est l'écran Transparence. Le journal ne quitte jamais l'appareil.

## Pour la suite

- [Installer](install.md) pour obtenir les binaires.
- [Limites](limits.md) pour ce que voient les relais et Apple.
- [Votre première conversation](../cli/first-conversation.md) pour essayer tout cela depuis le terminal.
